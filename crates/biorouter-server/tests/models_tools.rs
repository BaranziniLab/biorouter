//! A chat's Model setup tools on the daemon's side (Models PR 4): the host `biorouterd`
//! installs (`routes::models_tools`), driven one `ModelsToolCall` at a time the way the
//! `models` extension drives it, with every card answered through the real routes and the
//! desktop's proof, as the person's click does.
//!
//! What is pinned here:
//!
//! - `describe` opens no card, and a change opens exactly one, naming the provider, its tier
//!   and where its key goes;
//! - a denied card changes nothing, and an allowed one writes exactly what it named;
//! - `set_up_provider` opens the provider's credential card (the key masked, the address
//!   prefilled), and a key the provider refuses leaves the card open with Biorouter's sentence
//!   and saves nothing, without the key or the provider's words in anything the model reads;
//! - a key the provider accepts is saved and checked, and the call's live line names the check;
//!   an address that does not answer is saved only on Save anyway, and a key the provider
//!   refused never is, Save anyway or not;
//! - an address that changes while a card is open sends nothing and changes nothing, on an
//!   approval card (`check`, `switch_chat`) and on a provider card;
//! - a `check` card lists each target with its model's tier and address, and the warning line
//!   for an address that is not the provider's own; a `set_default` card states the tier of the
//!   model it names (an Ollama cloud tag is public, and so is a server on another machine);
//! - a `switch_chat` card sends nothing to the model it offers before the person allows it;
//! - an allowed `switch_chat` binds the chat through Gate A, which refuses a private chat;
//! - an allowed `set_default` writes the default and moves neither the launch pin nor a served
//!   page's standing;
//! - Stop while a card is open changes nothing and releases the chat's one card;
//! - a call admitted as Private reads a private target's check whole, and a Public one (a
//!   bridged Claude Code or Codex chat's) reads it reduced;
//! - `remove_provider_key` removes the provider's saved key only after Allow;
//! - `switch_chat` for a chat the daemon cannot reach opens no card;
//! - `set_worker` and `set_crew_task_model` write their setting only on Allow, and `clear` and
//!   `same_as_new_chats` remove it only on Allow;
//! - a second change in a chat whose card is open is refused at once, parks nothing and leaves
//!   the open card as it was;
//! - a bridged call with no time left to show a card opens none and changes nothing;
//! - a model name that is not one word (a second line, a bracketed phrase, over 200
//!   characters) is refused before any card is drawn;
//! - a public chat reads a private provider's model list by name only;
//! - `install_decision_model` for a Clef entry parks a card naming its download, its image
//!   projector, its fit for this computer and the bundled Llama Server, and starts the download
//!   only once the person allows the card: a denied or stopped card starts nothing;
//! - each account action (`add_account`, `rename_account`, `sign_out`, `remove_account`) parks
//!   one card that asks for the person's own proof before anything changes, and a denied card
//!   changes nothing: an account added for a key provider writes only that account, a name the
//!   provider already has is refused before the card and on it, a Claude Code account's sign-in
//!   step probes its own folder, the sign-out and removal cards name the Crew task model (a
//!   removal of an account in use is refused before any card), a removal signs the account out
//!   before its folder goes, and a main account is never signed out or removed;
//! - Gate A refuses a private chat's switch to a Claude Code account;
//! - `models__read accounts` reduces a private account for a public chat to its id, provider and
//!   tier;
//! - `install` and `sign_in {agent}` refuse a target or agent outside the closed list, answer
//!   at once for a tool already installed, and with no person to ask park nothing and say what
//!   to run on this computer;
//! - `download_local`, `install_speech_model` and `select_speech_model` refuse a runtime outside
//!   the list, a model no catalog names, an Ollama that is not running and an unknown speech
//!   model before any card is drawn.
//!
//! **Offline**: every provider it talks to is a loopback server, and the decision installer's
//! Llama Server is a fake that downloads nothing.
//! **One runtime** and **its own binary**: the user-action digest, the host and the pending
//! actions are process-global.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::default_worker::{WORKER_MODEL_KEY, WORKER_PROVIDER_KEY};
use biorouter::config::Config;
use biorouter::decision::error::DecisionResult;
use biorouter::decision::model::DecisionModelEntry;
use biorouter::model_setup::credentials;
use biorouter::model_setup::tool_host::{
    self, ModelsTool, ModelsToolCall, ToolProgress, NOT_A_MODEL_NAME,
};
use biorouter::model_setup::WITHHELD_DETAIL;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::affiliation::ModelAffiliation;
use biorouter::privacy::{CallCapability, ProviderTier, SessionClassification};
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage};
use biorouter::providers::decision::install::{
    DecisionInstaller, InstallState, LlamaServerInstalls, PullProgress, PullStage,
};
use biorouter::providers::llamacpp::{decision_catalog_entry, DecisionCatalogEntry};
use biorouter::providers::provider_profiles;
use biorouter::session::session_manager::{SessionManager, SessionType};
use biorouter_server::routes::models_tools::{
    ADDRESS_CHANGED_WHILE_OPEN, CARD_OPEN, NO_TIME_LEFT, STOPPED_WHILE_OPEN,
};
use biorouter_server::state::AppState;
use rmcp::model::ServerNotification;
use serde_json::{json, Value};
use serial_test::serial;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use wiremock::matchers::{any, body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const USER_KEY: &str = "models-tools-user-action-key";
const SECRET: &str = "models-tools-secret";
/// A throwaway key that must never reach anything the model reads.
const TYPED_KEY: &str = "sk-models-tools-typed-4c1d8e2f9a7b";
/// What the loopback provider says when it refuses a key: the provider's own words.
const PROVIDER_WORDS: &str = "models-tools-provider-words";

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("a runtime")
});

static STATE: tokio::sync::OnceCell<Arc<AppState>> = tokio::sync::OnceCell::const_new();

/// How many installs the fake Llama Server was asked for.
static CLEF_INSTALLS: AtomicUsize = AtomicUsize::new(0);

/// A Llama Server that downloads nothing: it is part of this install, holds no Clef file, and
/// an install reports half the entry and then all of it. Clef-Flash 9B's install takes
/// [`SLOW_INSTALL`], so a test can ask for another install while it runs.
struct FakeLlamaServer;

const SLOW_INSTALL: Duration = Duration::from_secs(3);

impl LlamaServerInstalls for FakeLlamaServer {
    fn available(&self) -> bool {
        true
    }

    fn downloaded(&self, _: &DecisionCatalogEntry) -> bool {
        false
    }

    fn downloaded_bytes(&self, _: &DecisionCatalogEntry) -> u64 {
        0
    }

    fn install(
        &self,
        catalog: &'static DecisionCatalogEntry,
        _: Duration,
        mut on_progress: Box<dyn FnMut(PullProgress) + Send>,
    ) -> futures::future::BoxFuture<'static, DecisionResult<DecisionModelEntry>> {
        CLEF_INSTALLS.fetch_add(1, SeqCst);
        Box::pin(async move {
            let total = catalog.total_bytes();
            on_progress(PullProgress {
                stage: PullStage::Downloading,
                status: "downloading".to_string(),
                completed_bytes: total / 2,
                total_bytes: total,
            });
            tokio::time::sleep(if catalog.name == "clef-flash-9b" {
                SLOW_INSTALL
            } else {
                Duration::from_millis(200)
            })
            .await;
            on_progress(PullProgress {
                stage: PullStage::Verifying,
                status: "success".to_string(),
                completed_bytes: total,
                total_bytes: total,
            });
            Ok(biorouter::providers::decision::llama_server::llama_server_entry(catalog))
        })
    }
}

/// The host's decision installer: no Ollama (its host does not resolve, so nothing is sent),
/// and the fake Llama Server.
static DECISIONS: LazyLock<DecisionInstaller> = LazyLock::new(|| {
    DecisionInstaller::new(|| Err("no Ollama in this test".to_string()))
        .with_llama_server(FakeLlamaServer)
});

/// The daemon's state, made once, with the desktop's user-action digest and the Model setup
/// host installed, as `biorouterd agent` installs them, over [`DECISIONS`].
async fn state() -> Arc<AppState> {
    STATE
        .get_or_init(|| async {
            let digest: [u8; 32] =
                <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
            biorouter_server::auth::install_user_action_digest(Some(digest));
            let state = AppState::new().await.expect("app state");
            biorouter_server::routes::models_tools::install_with_decision_installer(
                state.clone(),
                &DECISIONS,
            );
            assert!(tool_host::get().is_some(), "the host did not install");
            state
        })
        .await
        .clone()
}

fn run<F: std::future::Future<Output = ()>>(test: F) {
    RUNTIME.block_on(test);
}

/// A request to the full router with the daemon secret and the desktop's proof.
async fn http(method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("X-User-Action", USER_KEY)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = biorouter_server::routes::configure(state().await, SECRET.into())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())),
    )
}

/// A person's own chat.
async fn chat(name: &str) -> String {
    state()
        .await
        .session_manager()
        .create_session(
            std::env::temp_dir().join("models-tools"),
            name.to_owned(),
            SessionType::User,
        )
        .await
        .expect("a chat")
        .id
}

/// One card the call parked, as the chat shows it.
#[derive(Debug, Clone)]
struct Card {
    id: String,
    data: Value,
}

/// How each card is answered: the body posted to the card's route. `Value::Null` posts
/// nothing (the answer did something else, such as pressing Stop).
type Answer = Box<dyn Fn(&Card) -> Value + Send + Sync>;

fn allow() -> Answer {
    Box::new(|_| json!({"action": "allow_once"}))
}

fn deny() -> Answer {
    Box::new(|_| json!({"action": "deny"}))
}

/// The answer that presses Stop on the chat while its card is open.
fn stop(cancel: &CancellationToken) -> Answer {
    let cancel = cancel.clone();
    Box::new(move |_| {
        cancel.cancel();
        Value::Null
    })
}

/// The answer that moves `key` to `address` while the card is open, then gives `then`.
fn move_address_then(key: &'static str, address: String, then: Answer) -> Answer {
    Box::new(move |card: &Card| {
        Config::global()
            .set_param(key, Value::String(address.clone()))
            .unwrap();
        then(card)
    })
}

/// Who calls, as the dispatch admitted the call.
struct Caller {
    capability: CallCapability,
    cancel: CancellationToken,
    progress: Option<ToolProgress>,
    /// For a call a coding agent's child made over the tool bridge: the bridge's budget for
    /// it, as `BridgeGrant::call` scopes it.
    bridge_budget: Option<Duration>,
}

impl Caller {
    /// A public chat, a bridged Claude Code or Codex chat included: the tool bridge admits its
    /// calls on exactly this capability.
    fn public() -> Self {
        Self {
            capability: CallCapability::public_enforced(),
            cancel: CancellationToken::new(),
            progress: None,
            bridge_budget: None,
        }
    }

    /// The same caller, calling over a coding agent's tool bridge with `budget` left.
    fn bridged(mut self, budget: Duration) -> Self {
        self.bridge_budget = Some(budget);
        self
    }

    /// A chat on a private model on this machine.
    async fn private() -> Self {
        let provider: biorouter::agents::types::SharedProvider =
            Arc::new(tokio::sync::Mutex::new(Some(Arc::new(PrivateModel))));
        let capability = CallCapability::sample(&provider).await;
        assert_eq!(capability.tier(), ProviderTier::Private);
        Self {
            capability,
            cancel: CancellationToken::new(),
            progress: None,
            bridge_budget: None,
        }
    }

    /// The same caller, with its tool row's live line read from the returned receiver.
    fn with_progress(mut self) -> (Self, mpsc::Receiver<ServerNotification>) {
        let (sender, receiver) = mpsc::channel(64);
        self.progress = Some(ToolProgress::new("models-tools-test", sender));
        (self, receiver)
    }
}

/// A model on this machine: Private, and compatible with every institution.
struct PrivateModel;

#[async_trait::async_trait]
impl Provider for PrivateModel {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "models-tools-private-fixture"
    }

    fn get_model_config(&self) -> biorouter::model::ModelConfig {
        biorouter::model::ModelConfig::new_or_fail("synthetic")
    }

    fn tier(&self) -> ProviderTier {
        ProviderTier::Private
    }

    fn affiliation(&self) -> Option<ModelAffiliation> {
        Some(ModelAffiliation::Local)
    }

    async fn complete_with_model(
        &self,
        _: &biorouter::model::ModelConfig,
        _: &str,
        _: &[biorouter::conversation::message::Message],
        _: &[rmcp::model::Tool],
    ) -> Result<
        (biorouter::conversation::message::Message, ProviderUsage),
        biorouter::providers::errors::ProviderError,
    > {
        unreachable!("the capability fixture is never asked")
    }
}

/// A provider card reply the person answers again under the same id.
fn keeps_the_card_open(reply: &Value) -> bool {
    matches!(
        reply["status"].as_str(),
        Some("rejected" | "unreachable" | "incomplete")
    )
}

/// Call `tool`'s `action` from `session` as a public chat. See [`call_as`].
async fn call(
    session: &str,
    tool: ModelsTool,
    action: &str,
    params: Value,
    answers: Vec<Answer>,
) -> (Result<Value, String>, Vec<Card>, Vec<Value>) {
    call_as(Caller::public(), session, tool, action, params, answers).await
}

/// Call `tool`'s `action` from `session` as `caller`, answering each card it parks with the
/// next of `answers` through the route the card's kind uses. A card beyond `answers` is denied
/// or cancelled. A provider card the reply keeps open is answered again with the next answer.
async fn call_as(
    caller: Caller,
    session: &str,
    tool: ModelsTool,
    action: &str,
    params: Value,
    answers: Vec<Answer>,
) -> (Result<Value, String>, Vec<Card>, Vec<Value>) {
    state().await;
    let host = tool_host::get().expect("the host is installed");
    let budget = caller.bridge_budget;
    let call = tool_call(caller, session, tool, action, params);
    let task = tokio::spawn(async move {
        let answer = match budget {
            Some(budget) => {
                biorouter::providers::coding_agent::bridge::with_call_budget_for_test(
                    budget,
                    host.call(call),
                )
                .await
            }
            None => host.call(call).await,
        };
        answer.map_err(|error| error.to_string())
    });
    let mut cards: Vec<Card> = Vec::new();
    let mut replies = Vec::new();
    let mut answered = std::collections::HashSet::new();
    loop {
        for message in PendingUserActions::global().pending_cards_for_session(session) {
            let shown = serde_json::to_value(&message).unwrap();
            let data = shown["content"][0]["data"].clone();
            let id = data["id"].as_str().unwrap_or_default().to_owned();
            if id.is_empty() || !answered.insert(id.clone()) {
                continue;
            }
            let card = Card { id, data };
            cards.push(card.clone());
            let answer = answers.get(cards.len() - 1).map(|answer| answer(&card));
            if answer.as_ref().is_some_and(Value::is_null) {
                continue;
            }
            let reply = if card.data["actionType"] == "secretRequest" {
                let mut body = answer.unwrap_or_else(|| json!({"cancelled": true}));
                body["id"] = json!(card.id);
                http("POST", "/action-required/secrets", body).await
            } else {
                let mut body = answer.unwrap_or_else(|| json!({"action": "deny"}));
                body["id"] = json!(card.id);
                body["principalType"] = json!("Tool");
                body["sessionId"] = json!(session);
                http("POST", "/action-required/tool-confirmation", body).await
            };
            assert_eq!(reply.0, StatusCode::OK, "{}", reply.1);
            replies.push(reply.1);
            if replies.last().is_some_and(keeps_the_card_open) {
                answered.remove(&card.id);
            }
        }
        if task.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (task.await.expect("the call ran"), cards, replies)
}

/// One call of `tool`'s `action` from `session` as `caller`, as the extension hands it over.
fn tool_call(
    caller: Caller,
    session: &str,
    tool: ModelsTool,
    action: &str,
    params: Value,
) -> ModelsToolCall {
    ModelsToolCall {
        tool,
        action: action.to_owned(),
        params,
        session_id: session.to_owned(),
        tool_call_id: Some(format!("call-{}", uuid::Uuid::new_v4())),
        capability: caller.capability,
        cancel: caller.cancel,
        approvals: Arc::clone(PendingUserActions::global()),
        sessions: Arc::new(SessionManager::instance()),
        progress: caller.progress,
    }
}

/// The ids of the cards open in `session`.
fn open_card_ids(session: &str) -> Vec<String> {
    PendingUserActions::global()
        .pending_cards_for_session(session)
        .into_iter()
        .filter_map(|message| {
            let shown = serde_json::to_value(&message).ok()?;
            shown["content"][0]["data"]["id"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

/// What a provider card's person types: `key` into the required password box, `address` into
/// the host field, every other field left as prefilled (an optional secret, such as custom
/// headers, left blank).
fn typed(key: &'static str, address: String, save_anyway: bool) -> Answer {
    Box::new(move |card: &Card| {
        let mut values = serde_json::Map::new();
        for field in card.data["keys"].as_array().expect("keys") {
            let name = field["key"].as_str().unwrap().to_owned();
            let value = match field["hint"]["kind"].as_str() {
                Some("secret") if field["required"] == true => Some(key.to_string()),
                Some("secret") => None,
                _ if name.ends_with("_HOST") => Some(address.clone()),
                _ => field["hint"]["value"].as_str().map(str::to_owned),
            };
            if let Some(value) = value {
                values.insert(name, json!(value));
            }
        }
        json!({"values": values, "saveAnyway": save_anyway})
    })
}

/// A chat-completions reply carrying `text`.
fn text_reply(text: &str) -> Value {
    json!({
        "id": "chatcmpl-models-tools",
        "object": "chat.completion",
        "created": 1,
        "model": "gpt-4o",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}
    })
}

/// A chat-completions reply that calls the check's tool.
fn tool_call_reply() -> Value {
    json!({
        "id": "chatcmpl-models-tools-tool",
        "object": "chat.completion",
        "created": 1,
        "model": "gpt-4o",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_models_tools",
                    "type": "function",
                    "function": {"name": "get_weather", "arguments": "{\"location\":\"San Francisco\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}
    })
}

/// A loopback OpenAI that answers a check's requests carrying `key` and refuses any other.
/// `models_status` is what its model listing (the candidate check) answers.
async fn openai_that_accepts(key: &str, models_status: u16) -> MockServer {
    let server = MockServer::start().await;
    let bearer = format!("Bearer {key}");
    let listing = if models_status == 200 {
        ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [{"id": "gpt-4o", "object": "model"}]
        }))
    } else {
        ResponseTemplate::new(models_status)
    };
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(listing)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", bearer.as_str()))
        .and(body_string_contains("get_weather"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tool_call_reply()))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", bearer.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(text_reply("OK")))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(401).set_body_string(format!(
            "{{\"error\":{{\"message\":\"{PROVIDER_WORDS}\"}}}}"
        )))
        .with_priority(10)
        .mount(&server)
        .await;
    server
}

/// A loopback server that fails every request on its side.
async fn a_failing_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    server
}

/// A loopback server that fails every request and counts them, so an [`Answer`] can read the
/// count while its card is still open.
async fn a_recording_server() -> (MockServer, Arc<AtomicUsize>) {
    let server = MockServer::start().await;
    let received = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&received);
    Mock::given(any())
        .respond_with(move |_: &wiremock::Request| {
            count.fetch_add(1, SeqCst);
            ResponseTemplate::new(500)
        })
        .mount(&server)
        .await;
    (server, received)
}

async fn requests_to(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .map_or(0, |requests| requests.len())
}

/// The lines a caller's tool row showed, in order.
fn live_lines(receiver: &mut mpsc::Receiver<ServerNotification>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(notification) = receiver.try_recv() {
        if let ServerNotification::ProgressNotification(progress) = notification {
            lines.extend(progress.params.message);
        }
    }
    lines
}

/// Make `session` private, as a turn on a private model does.
async fn make_private(session: &str) {
    state()
        .await
        .session_manager()
        .update(session)
        .raise_privacy(SessionClassification::Private, "turn:fixture")
        .apply()
        .await
        .expect("the chat is private");
}

/// The prompt an approval card shows.
fn prompt_of(card: &Card) -> String {
    card.data["prompt"].as_str().unwrap_or_default().to_owned()
}

/// OpenAI with a throwaway key, at a loopback server that refuses every request.
async fn openai_at_a_refusing_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(401).set_body_string(format!(
            "{{\"error\":{{\"message\":\"{PROVIDER_WORDS}\"}}}}"
        )))
        .mount(&server)
        .await;
    let config = Config::global();
    config.set_param("OPENAI_HOST", server.uri()).unwrap();
    config
        .set_secret("OPENAI_API_KEY", &"sk-models-tools-seeded".to_string())
        .unwrap();
    server
}

fn host_of(uri: &str) -> String {
    uri.trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_string()
}

#[test]
#[serial]
fn describe_opens_no_card() {
    run(async {
        let session = chat("describe").await;
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "describe",
            json!({}),
            Vec::new(),
        )
        .await;
        let answer = answer.expect("describe answers");
        assert!(cards.is_empty(), "describe parked {cards:?}");
        assert!(answer["actions"]["switch_chat"].is_object(), "{answer}");
    });
}

#[test]
#[serial]
fn a_denied_default_changes_nothing_and_an_allowed_one_writes_what_the_card_named() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        let session = chat("set-default").await;
        let params = json!({"provider": "openai", "model": "gpt-4o"});

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            params.clone(),
            vec![deny()],
        )
        .await;
        assert!(answer.is_err(), "a denied card answered {answer:?}");
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(config.get_biorouter_provider().unwrap(), "ollama");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            params,
            vec![allow()],
        )
        .await;
        answer.expect("an allowed default is written");
        let prompt = cards[0].data["prompt"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            prompt.contains("New chats will start on OpenAI gpt-4o (Public)."),
            "{prompt}"
        );
        assert!(
            prompt.contains(&format!("Sends requests to {}.", host_of(&server.uri()))),
            "the card does not say where the key goes: {prompt}"
        );
        assert_eq!(cards[0].data["toolName"], "models__change");
        assert_eq!(config.get_biorouter_provider().unwrap(), "openai");
        assert_eq!(config.get_biorouter_model().unwrap(), "gpt-4o");
    });
}

#[test]
#[serial]
fn a_refused_key_leaves_the_card_open_and_saves_nothing_even_on_save_anyway() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        let _ = config.delete_secret("OPENAI_API_KEY");
        let session = chat("set-up").await;
        let address = server.uri();

        let (answer, cards, replies) = call(
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "openai"}),
            // Typed and refused; typed again with Save anyway and still refused, because the
            // provider answered; then the person closes the card.
            vec![
                typed(TYPED_KEY, address.clone(), false),
                typed(TYPED_KEY, address.clone(), true),
            ],
        )
        .await;

        let card = &cards[0].data;
        assert_eq!(card["actionType"], "secretRequest");
        assert_eq!(card["destination"]["kind"], "provider");
        assert_eq!(card["destination"]["provider"], "openai");
        assert_eq!(card["destination"]["line"]["tier"], "public");
        let keys = card["keys"].as_array().unwrap();
        let key = keys.iter().find(|k| k["key"] == "OPENAI_API_KEY").unwrap();
        assert_eq!(key["hint"]["kind"], "secret");
        assert!(
            key["hint"].get("value").is_none(),
            "a key is never prefilled"
        );
        let host = keys.iter().find(|k| k["key"] == "OPENAI_HOST").unwrap();
        assert_eq!(host["hint"]["kind"], "address");
        assert_eq!(host["hint"]["value"], json!(address));

        assert_eq!(replies.len(), 3, "{replies:?}");
        for reply in &replies[..2] {
            assert_eq!(reply["status"], "rejected", "{replies:?}");
            assert!(
                reply["sentence"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("OpenAI did not accept this key"),
                "{reply:?}"
            );
        }
        assert_eq!(replies[2]["status"], "cancelled", "{replies:?}");

        let answer = answer.expect_err("a refused key is not saved");
        assert!(answer.contains("Nothing was saved"), "{answer}");
        assert!(
            !answer.contains(TYPED_KEY) && !answer.contains(PROVIDER_WORDS),
            "{answer}"
        );
        assert!(
            config.get_secret::<String>("OPENAI_API_KEY").is_err(),
            "a refused key was saved"
        );
    });
}

#[test]
#[serial]
fn removing_a_key_waits_for_allow() {
    run(async {
        let _server = openai_at_a_refusing_server().await;
        let config = Config::global();
        let session = chat("remove-key").await;

        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "remove_provider_key",
            json!({"provider": "openai"}),
            vec![deny()],
        )
        .await;
        assert!(answer.is_err());
        assert!(config.get_secret::<String>("OPENAI_API_KEY").is_ok());

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_provider_key",
            json!({"provider": "openai"}),
            vec![allow()],
        )
        .await;
        let answer = answer.expect("an allowed removal runs");
        assert_eq!(answer["removed"], json!(["OPENAI_API_KEY"]));
        let prompt = cards[0].data["prompt"].as_str().unwrap_or_default();
        assert!(
            prompt.starts_with("Removes the saved key for OpenAI."),
            "{prompt}"
        );
        assert!(config.get_secret::<String>("OPENAI_API_KEY").is_err());
    });
}

#[test]
#[serial]
fn switching_a_chat_the_daemon_cannot_reach_opens_no_card() {
    run(async {
        let _server = openai_at_a_refusing_server().await;
        let (answer, cards, _) = call(
            "no-such-chat",
            ModelsTool::Change,
            "switch_chat",
            json!({"provider": "openai", "model": "gpt-4o"}),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        let answer = answer.expect_err("an unknown chat is refused");
        assert!(answer.contains("Nothing was changed"), "{answer}");
    });
}

#[test]
#[serial]
fn an_accepted_key_is_saved_and_checked_and_the_live_line_names_the_check() {
    run(async {
        let server = openai_that_accepts(TYPED_KEY, 200).await;
        let config = Config::global();
        config.set_param("OPENAI_HOST", server.uri()).unwrap();
        let _ = config.delete_secret("OPENAI_API_KEY");
        let session = chat("accepted-key").await;
        let (caller, mut receiver) = Caller::public().with_progress();

        let (answer, cards, replies) = call_as(
            caller,
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![typed(TYPED_KEY, server.uri(), false)],
        )
        .await;

        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(replies[0]["status"], "configured", "{replies:?}");
        let answer = answer.expect("an accepted key is saved");
        assert!(
            answer["saved"]
                .as_array()
                .is_some_and(|saved| saved.contains(&json!("OPENAI_API_KEY"))),
            "{answer}"
        );
        assert_eq!(answer["saved_without_a_check"], false, "{answer}");
        let check = &answer["check"];
        assert_eq!(check["done"], true, "{check}");
        let target = &check["targets"][0];
        assert_eq!(target["target"]["provider"], "openai", "{check}");
        assert_eq!(target["name"], "OpenAI", "the list names it by id: {check}");
        assert_eq!(target["result"]["outcome"], "passed", "{check}");
        let text = answer.to_string();
        assert!(
            !text.contains(TYPED_KEY) && !text.contains(PROVIDER_WORDS),
            "{text}"
        );
        assert_eq!(
            config.get_secret::<String>("OPENAI_API_KEY").unwrap(),
            TYPED_KEY,
            "the typed key was not the one saved"
        );
        // The check's two requests reached the provider with the typed key: any other key is
        // answered 401, which would not pass.
        let completions = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/v1/chat/completions")
            .count();
        assert!(completions >= 2, "{completions} chat requests");

        let lines = live_lines(&mut receiver);
        assert!(
            lines
                .first()
                .is_some_and(|line| line.starts_with("Checking OpenAI")),
            "the tool row showed {lines:?}"
        );
    });
}

#[test]
#[serial]
fn an_address_that_does_not_answer_is_saved_only_on_save_anyway() {
    run(async {
        // The model listing fails on the server's side; a chat request carrying the key works.
        let server = openai_that_accepts(TYPED_KEY, 500).await;
        let config = Config::global();
        config.set_param("OPENAI_HOST", server.uri()).unwrap();
        let _ = config.delete_secret("OPENAI_API_KEY");
        let session = chat("unreachable").await;

        let (answer, _, replies) = call(
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![
                typed(TYPED_KEY, server.uri(), false),
                typed(TYPED_KEY, server.uri(), true),
            ],
        )
        .await;

        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(replies[0]["status"], "unreachable", "{replies:?}");
        assert!(
            replies[0]["sentence"]
                .as_str()
                .unwrap_or_default()
                .starts_with("OpenAI could not be reached at the address on this card"),
            "{:?}",
            replies[0]
        );
        assert_eq!(replies[0]["address"], json!(host_of(&server.uri())));
        assert_eq!(replies[1]["status"], "configured", "{replies:?}");

        let answer = answer.expect("Save anyway saves");
        assert_eq!(answer["saved_without_a_check"], true, "{answer}");
        assert!(answer["check"].is_object(), "{answer}");
        assert_eq!(
            config.get_secret::<String>("OPENAI_API_KEY").unwrap(),
            TYPED_KEY
        );
    });
}

#[test]
#[serial]
fn a_check_whose_address_moved_while_its_card_was_open_sends_nothing() {
    run(async {
        let first = openai_at_a_refusing_server().await;
        let second = a_failing_server().await;
        let session = chat("check-moved").await;

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "check",
            json!({"targets": [{"provider": "openai", "model": "gpt-4o"}]}),
            vec![move_address_then("OPENAI_HOST", second.uri(), allow())],
        )
        .await;

        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a moved address sends nothing"),
            ADDRESS_CHANGED_WHILE_OPEN
        );
        assert_eq!(requests_to(&first).await, 0);
        assert_eq!(requests_to(&second).await, 0);
    });
}

#[test]
#[serial]
fn a_switch_whose_address_moved_while_its_card_was_open_binds_nothing() {
    run(async {
        let first = openai_at_a_refusing_server().await;
        let second = a_failing_server().await;
        let session = chat("switch-moved").await;
        let agent = state()
            .await
            .get_agent(session.clone())
            .await
            .expect("the chat's agent");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "switch_chat",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![move_address_then("OPENAI_HOST", second.uri(), allow())],
        )
        .await;

        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a moved address binds nothing"),
            ADDRESS_CHANGED_WHILE_OPEN
        );
        assert!(
            agent.provider().await.is_err(),
            "the chat was bound to a model"
        );
        assert_eq!(requests_to(&first).await, 0);
        assert_eq!(requests_to(&second).await, 0);
    });
}

#[test]
#[serial]
fn a_provider_card_whose_address_moved_while_open_saves_nothing() {
    run(async {
        let first = a_failing_server().await;
        let second = a_failing_server().await;
        let config = Config::global();
        // Ollama's address is not a card field (it moves the tier), so the card cannot carry
        // a change to it: the submit re-reads it.
        config.set_param("OLLAMA_HOST", first.uri()).unwrap();
        let _ = config.delete("OLLAMA_NUM_CTX");
        let session = chat("card-moved").await;

        let (answer, cards, replies) = call(
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "ollama"}),
            vec![move_address_then(
                "OLLAMA_HOST",
                second.uri(),
                Box::new(|_| json!({"values": {"OLLAMA_NUM_CTX": "65536"}})),
            )],
        )
        .await;

        assert_eq!(cards[0].data["destination"]["provider"], "ollama");
        assert_eq!(replies[0]["status"], "failed", "{replies:?}");
        assert_eq!(replies[0]["reason"], credentials::ADDRESS_CHANGED);
        let answer = answer.expect_err("a moved address saves nothing");
        assert!(
            answer.contains("Nothing was saved") && answer.contains(credentials::ADDRESS_CHANGED),
            "{answer}"
        );
        assert!(
            config.get_param::<Value>("OLLAMA_NUM_CTX").is_err(),
            "a setting was saved"
        );
        assert_eq!(requests_to(&first).await, 0);
        assert_eq!(requests_to(&second).await, 0);
        let _ = config.delete("OLLAMA_HOST");
    });
}

#[test]
#[serial]
fn a_check_card_lists_each_target_with_its_tier_and_address() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        let _ = config.delete("ANTHROPIC_HOST");
        let session = chat("check-card").await;

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "check",
            json!({"targets": [
                {"provider": "openai", "model": "gpt-4o"},
                {"provider": "anthropic"}
            ]}),
            vec![deny()],
        )
        .await;

        assert!(answer.is_err(), "a denied check answered {answer:?}");
        let prompt = prompt_of(&cards[0]);
        let host = host_of(&server.uri());
        for line in [
            "Check 2 models with a few short requests each?".to_string(),
            "OpenAI gpt-4o (Public)".to_string(),
            format!("Sends requests to {host}."),
            format!("Sends your key to {host}, not api.openai.com."),
            "Sends requests to api.anthropic.com.".to_string(),
        ] {
            assert!(prompt.contains(&line), "no `{line}` in {prompt}");
        }
        assert!(
            prompt
                .lines()
                .any(|line| line.starts_with("Anthropic ") && line.ends_with("(Public)")),
            "the second target has no line naming its model: {prompt}"
        );
        assert!(
            !prompt.contains("not api.anthropic.com"),
            "a default address got a warning: {prompt}"
        );
        assert_eq!(
            requests_to(&server).await,
            0,
            "a denied check sent requests"
        );
    });
}

#[test]
#[serial]
fn a_setting_card_states_the_tier_of_the_model_it_names() {
    run(async {
        let config = Config::global();
        let _ = config.delete("OLLAMA_HOST");
        let session = chat("setting-cards").await;
        let cloud = json!({"provider": "ollama", "model": "gpt-oss:120b-cloud"});
        let cloud_line = "Ollama sends this model to ollama.com, so it is public.";

        for (action, headline) in [
            (
                "set_default",
                "New chats will start on Ollama gpt-oss:120b-cloud (Public).",
            ),
            (
                "set_worker",
                "Subagents will run on Ollama gpt-oss:120b-cloud (Public) unless a spawn names another model.",
            ),
            (
                "set_crew_task_model",
                "Crew tasks will start on Ollama gpt-oss:120b-cloud (Public).",
            ),
        ] {
            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                action,
                cloud.clone(),
                vec![deny()],
            )
            .await;
            assert!(answer.is_err(), "{action}: {answer:?}");
            let prompt = prompt_of(&cards[0]);
            assert!(prompt.starts_with(headline), "{action}: {prompt}");
            assert!(prompt.contains(cloud_line), "{action}: {prompt}");
            assert!(!prompt.contains("(Private"), "{action}: {prompt}");
        }

        let (_, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            json!({"provider": "ollama", "model": "qwen3.8:27b"}),
            vec![deny()],
        )
        .await;
        let prompt = prompt_of(&cards[0]);
        assert!(
            prompt.starts_with("New chats will start on Ollama qwen3.8:27b (Private)."),
            "{prompt}"
        );
        assert!(!prompt.contains(cloud_line), "{prompt}");

        // Another server on this computer is still private; one on another machine is public,
        // and its card says why. Drawing either sends nothing.
        let (server, received) = a_recording_server().await;
        let elsewhere = "http://198.51.100.7:11434".to_string();
        let moved_line = "Its address is not the provider's own, so it is public.";
        for (address, tier, says_moved) in [
            (server.uri(), "Private", false),
            (elsewhere, "Public", true),
        ] {
            config.set_param("OLLAMA_HOST", address).unwrap();
            let (_, cards, _) = call(
                &session,
                ModelsTool::Change,
                "set_default",
                json!({"provider": "ollama", "model": "qwen3.8:27b"}),
                vec![deny()],
            )
            .await;
            let prompt = prompt_of(&cards[0]);
            assert!(
                prompt.starts_with(&format!(
                    "New chats will start on Ollama qwen3.8:27b ({tier})."
                )),
                "{prompt}"
            );
            assert_eq!(prompt.contains(moved_line), says_moved, "{prompt}");
        }
        assert_eq!(received.load(SeqCst), 0, "drawing a card sent a request");
        let _ = config.delete("OLLAMA_HOST");
    });
}

/// Safety review 3: the card that offers to switch a chat is drawn from metadata alone. The
/// model it names is at a recording server, which receives nothing while the card, its tier
/// line and its DR-26 preview are drawn, while the card waits, or once the person declines.
#[test]
#[serial]
fn switch_chat_card_sends_nothing_before_confirm() {
    run(async {
        let config = Config::global();
        let (server, received) = a_recording_server().await;
        for (address, key) in [
            ("OPENAI_HOST", "OPENAI_API_KEY"),
            ("VERSA_AZURE_ENDPOINT", "VERSA_AZURE_API_KEY"),
        ] {
            config.set_param(address, server.uri()).unwrap();
            config
                .set_secret(key, &"models-tools-seeded".to_string())
                .unwrap();
        }
        config.set_param("OLLAMA_HOST", server.uri()).unwrap();

        for (provider, model, headline) in [
            (
                "openai",
                "gpt-4o",
                "This chat will use OpenAI gpt-4o (Public) from your next message.",
            ),
            // A model whose facts this process never read from its server.
            (
                "ollama",
                "models-tools-unread:1b",
                "This chat will use Ollama models-tools-unread:1b (Private) from your next message.",
            ),
            (
                "versa_azure",
                "gpt-5.5",
                "This chat will use Versa API Azure gpt-5.5 (Public) from your next message.",
            ),
        ] {
            let session = chat(&format!("switch-sends-nothing-{provider}")).await;
            let agent = state()
                .await
                .get_agent(session.clone())
                .await
                .expect("the chat's agent");
            let while_open = Arc::new(AtomicUsize::new(usize::MAX));
            let seen = Arc::clone(&while_open);
            let server_received = Arc::clone(&received);
            let look_then_deny: Answer = Box::new(move |_| {
                // Long enough for a request sent while the card was drawn to arrive.
                std::thread::sleep(Duration::from_millis(400));
                seen.store(server_received.load(SeqCst), SeqCst);
                json!({"action": "deny"})
            });

            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                "switch_chat",
                json!({"provider": provider, "model": model}),
                vec![look_then_deny],
            )
            .await;

            assert_eq!(cards.len(), 1, "{provider}: {cards:?}");
            let prompt = prompt_of(&cards[0]);
            assert!(prompt.starts_with(headline), "{prompt}");
            assert!(
                prompt.contains(&host_of(&server.uri())),
                "the card is not for the recording server: {prompt}"
            );
            assert_eq!(
                while_open.load(SeqCst),
                0,
                "{provider}: a request was sent while the card was open"
            );
            assert_eq!(
                answer.expect_err("a denied card"),
                "The person declined. Nothing was changed."
            );
            assert!(
                agent.provider().await.is_err(),
                "{provider}: the chat was bound"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(
                received.load(SeqCst),
                0,
                "{provider}: a request was sent after the person declined"
            );
        }
        for key in ["OLLAMA_HOST", "VERSA_AZURE_ENDPOINT"] {
            let _ = config.delete(key);
        }
        let _ = config.delete_secret("VERSA_AZURE_API_KEY");
    });
}

/// SD-12 and SD-10: a chat's `set_default` writes what new chats start on and nothing else.
/// The configuration the daemon was launched with stays pinned as it was, and a served page
/// keeps the standing it had. (Only a person's own provider choice in the served page moves
/// those: `only_the_provider_routes_adopt` in `privacy_guard_wiring.rs`.)
#[test]
#[serial]
fn a_card_set_default_leaves_the_launch_pin_alone() {
    run(async {
        let _server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        // As `biorouterd` records them at launch: the configuration, and a served page whose
        // operator chose a private model.
        biorouter_server::launch::record_launch_state(true);
        let token = "models-tools-browser-token";
        biorouter_server::auth::install_served_operator(token.to_string(), ProviderTier::Private);
        let mut page = axum::http::HeaderMap::new();
        page.insert(
            axum::http::header::COOKIE,
            format!("biorouter_session={token}").parse().unwrap(),
        );
        let pins = || -> Vec<(&str, Option<String>)> {
            biorouter_server::launch::pinned_config_keys()
                .map(|key| (key, biorouter_server::launch::pinned_value(key)))
                .collect()
        };
        let pinned = pins();
        for (key, value) in [
            ("BIOROUTER_PROVIDER", "ollama"),
            ("BIOROUTER_MODEL", "qwen3.8:27b"),
        ] {
            assert!(
                pinned.contains(&(key, Some(value.to_string()))),
                "the fixture did not pin {key}: {pinned:?}"
            );
        }
        assert_eq!(
            biorouter_server::auth::served_operator_capability(&page),
            ProviderTier::Private,
            "the fixture's served page has no standing to keep"
        );
        assert_eq!(
            biorouter_server::launch::capability_config_moved_since_launch(),
            None
        );

        let session = chat("launch-pin").await;
        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![allow()],
        )
        .await;
        answer.expect("an allowed default is written");
        assert_eq!(config.get_biorouter_provider().unwrap(), "openai");
        assert_eq!(config.get_biorouter_model().unwrap(), "gpt-4o");

        assert_eq!(pins(), pinned, "the card moved the launch pin");
        assert_eq!(
            biorouter_server::launch::capability_config_moved_since_launch().as_deref(),
            Some("BIOROUTER_PROVIDER"),
            "a default a card wrote must read as a change since launch, so SD-12's exemption ends"
        );
        assert_eq!(
            biorouter_server::auth::served_operator_capability(&page),
            ProviderTier::Private,
            "the card moved the served page's standing"
        );
    });
}

#[test]
#[serial]
fn an_allowed_switch_binds_the_chat_and_a_private_chat_is_refused() {
    run(async {
        let _server = openai_at_a_refusing_server().await;
        let session = chat("switch").await;
        let agent = state()
            .await
            .get_agent(session.clone())
            .await
            .expect("the chat's agent");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "switch_chat",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![allow()],
        )
        .await;
        let answer = answer.expect("an allowed switch binds");
        assert_eq!(answer["switched"]["provider"], "openai", "{answer}");
        assert!(
            prompt_of(&cards[0])
                .starts_with("This chat will use OpenAI gpt-4o (Public) from your next message."),
            "{}",
            prompt_of(&cards[0])
        );
        let bound = agent.provider().await.expect("the chat is bound");
        assert_eq!(bound.get_name(), "openai");
        assert_eq!(bound.get_model_config().model_name, "gpt-4o");

        let private = chat("switch-private").await;
        make_private(&private).await;
        let agent = state()
            .await
            .get_agent(private.clone())
            .await
            .expect("the private chat's agent");
        let (answer, cards, _) = call(
            &private,
            ModelsTool::Change,
            "switch_chat",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![allow()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a private chat cannot move to a public model"),
            "This chat holds private content, so it can't move to a public model. Nothing was changed."
        );
        assert!(
            agent.provider().await.is_err(),
            "the private chat was bound to a public model"
        );
    });
}

#[test]
#[serial]
fn stop_while_a_card_is_open_changes_nothing_and_frees_the_chat() {
    run(async {
        let _server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        let _ = config.delete_secret("OPENAI_API_KEY");
        let session = chat("stop").await;
        let params = json!({"provider": "openai", "model": "gpt-4o"});

        let caller = Caller::public();
        let cancel = caller.cancel.clone();
        let (answer, cards, _) = call_as(
            caller,
            &session,
            ModelsTool::Change,
            "set_default",
            params.clone(),
            vec![stop(&cancel)],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(answer.expect_err("a stopped card"), STOPPED_WHILE_OPEN);
        assert_eq!(config.get_biorouter_provider().unwrap(), "ollama");
        assert!(PendingUserActions::global()
            .pending_cards_for_session(&session)
            .is_empty());

        let caller = Caller::public();
        let cancel = caller.cancel.clone();
        let (answer, cards, _) = call_as(
            caller,
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "openai"}),
            vec![stop(&cancel)],
        )
        .await;
        assert_eq!(
            answer.expect_err("a stopped provider card"),
            "Nothing was saved: the chat was stopped."
        );
        assert!(
            !credentials::is_provider_card(&cards[0].id),
            "the stopped provider card is still registered"
        );
        assert!(PendingUserActions::global()
            .pending_cards_for_session(&session)
            .is_empty());
        assert!(config.get_secret::<String>("OPENAI_API_KEY").is_err());

        // The chat's one card was released: the next change opens its card.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            params,
            vec![deny()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a denied card"),
            "The person declined. Nothing was changed."
        );
    });
}

/// Every step of a check job's first target, and the step sentences in its result.
fn sentences(job: &Value) -> Vec<String> {
    let target = &job["targets"][0];
    let mut sentences: Vec<String> = Vec::new();
    for steps in [&target["steps"], &target["result"]["steps"]] {
        for step in steps.as_array().into_iter().flatten() {
            sentences.push(step["sentence"].as_str().unwrap_or_default().to_owned());
        }
    }
    sentences
}

#[test]
#[serial]
fn a_private_call_reads_a_private_check_whole_and_a_public_one_reduced() {
    run(async {
        let server = a_failing_server().await;
        let config = Config::global();
        config.set_param("OLLAMA_HOST", server.uri()).unwrap();
        let session = chat("private-check").await;
        let params = json!({"targets": [{"provider": "ollama", "model": "qwen3.8:27b"}]});

        let (answer, _, _) = call_as(
            Caller::private().await,
            &session,
            ModelsTool::Change,
            "check",
            params.clone(),
            vec![allow()],
        )
        .await;
        let whole = answer.expect("the check ran");
        assert_eq!(whole["done"], true, "{whole}");
        assert_eq!(
            whole["targets"][0]["target"]["model"], "qwen3.8:27b",
            "{whole}"
        );
        let read = sentences(&whole);
        assert!(!read.is_empty(), "{whole}");
        assert!(
            read.iter().all(|sentence| sentence != WITHHELD_DETAIL),
            "a private call read {read:?}"
        );

        let (answer, _, _) =
            call(&session, ModelsTool::Change, "check", params, vec![allow()]).await;
        let reduced = answer.expect("the check ran");
        assert!(
            reduced["targets"][0]["target"].get("model").is_none(),
            "{reduced}"
        );
        let read = sentences(&reduced);
        assert!(!read.is_empty(), "{reduced}");
        assert!(
            read.iter().all(|sentence| sentence == WITHHELD_DETAIL),
            "a public call read {read:?}"
        );
        assert!(
            !reduced.to_string().contains(&host_of(&server.uri())),
            "{reduced}"
        );
        let _ = config.delete("OLLAMA_HOST");
    });
}

/// A Claude Code or Codex chat's call reaches the host through the tool bridge, which admits it
/// on a Public capability ([`Caller::public`]): its result is the reduced shape, with no model,
/// no address and no step sentence of a private provider.
#[test]
#[serial]
fn a_bridged_set_up_provider_result_is_the_reduced_shape() {
    run(async {
        let server = a_failing_server().await;
        let config = Config::global();
        config.set_param("OLLAMA_HOST", server.uri()).unwrap();
        let _ = config.delete("OLLAMA_NUM_CTX");
        let session = chat("bridged").await;
        let values = |save_anyway: bool| -> Answer {
            Box::new(
                move |_| json!({"values": {"OLLAMA_NUM_CTX": "65536"}, "saveAnyway": save_anyway}),
            )
        };

        let (answer, _, replies) = call(
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "ollama", "model": "qwen3.8:27b"}),
            vec![values(false), values(true)],
        )
        .await;

        assert_eq!(replies[0]["status"], "unreachable", "{replies:?}");
        assert_eq!(replies[1]["status"], "configured", "{replies:?}");
        let answer = answer.expect("Save anyway saves");
        assert_eq!(answer["saved"], json!(["OLLAMA_NUM_CTX"]), "{answer}");
        assert_eq!(answer["saved_without_a_check"], true, "{answer}");
        let check = &answer["check"];
        assert!(
            check["targets"][0]["target"].get("model").is_none(),
            "{answer}"
        );
        if let Some(result) = check["targets"][0].get("result") {
            assert!(result.get("model").is_none(), "{answer}");
        }
        let read = sentences(check);
        assert!(!read.is_empty(), "{answer}");
        assert!(
            read.iter().all(|sentence| sentence == WITHHELD_DETAIL),
            "a bridged call read {read:?}"
        );
        assert!(
            !answer.to_string().contains(&host_of(&server.uri())),
            "{answer}"
        );
        let _ = config.delete("OLLAMA_NUM_CTX");
        let _ = config.delete("OLLAMA_HOST");
    });
}

/// The default worker model the configuration holds, as `default_worker` reads it.
fn saved_worker() -> (Option<String>, Option<String>) {
    let config = Config::global();
    (
        config.get_param::<String>(WORKER_PROVIDER_KEY).ok(),
        config.get_param::<String>(WORKER_MODEL_KEY).ok(),
    )
}

#[test]
#[serial]
fn a_worker_card_writes_the_worker_only_on_allow_and_clear_removes_it_only_on_allow() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        for key in [WORKER_PROVIDER_KEY, WORKER_MODEL_KEY] {
            let _ = config.delete(key);
        }
        let session = chat("set-worker").await;
        let params = json!({"provider": "openai", "model": "gpt-4o"});

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_worker",
            params.clone(),
            vec![deny()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a denied worker card"),
            "The person declined. Nothing was changed."
        );
        assert_eq!(saved_worker(), (None, None), "Deny wrote the worker");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_worker",
            params,
            vec![allow()],
        )
        .await;
        assert_eq!(
            answer.expect("an allowed worker card writes"),
            json!({"worker": {"provider": "openai", "model": "gpt-4o"}})
        );
        assert!(
            prompt_of(&cards[0]).starts_with(
                "Subagents will run on OpenAI gpt-4o (Public) unless a spawn names another model."
            ),
            "{}",
            prompt_of(&cards[0])
        );
        assert_eq!(
            saved_worker(),
            (Some("openai".to_string()), Some("gpt-4o".to_string()))
        );

        // `clear`: a denied card leaves the worker as it was.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_worker",
            json!({"clear": true}),
            vec![deny()],
        )
        .await;
        assert!(answer.is_err(), "{answer:?}");
        assert_eq!(
            prompt_of(&cards[0]),
            "Subagents will run on their chat's own model unless a spawn names another."
        );
        assert_eq!(
            saved_worker(),
            (Some("openai".to_string()), Some("gpt-4o".to_string())),
            "a denied clear removed the worker"
        );

        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "set_worker",
            json!({"clear": true}),
            vec![allow()],
        )
        .await;
        assert_eq!(answer.expect("an allowed clear"), json!({"worker": null}));
        assert_eq!(
            saved_worker(),
            (None, None),
            "an allowed clear left the worker"
        );
        assert_eq!(
            requests_to(&server).await,
            0,
            "a setting card sent a request"
        );
    });
}

#[test]
#[serial]
fn a_crew_task_card_writes_on_allow_and_same_as_new_chats_removes_it_only_on_allow() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        let _ = config.delete("CREW_TASK_MODEL");
        let saved = || config.get_param::<Value>("CREW_TASK_MODEL").ok();
        let session = chat("crew-task-model").await;
        let params = json!({"provider": "openai", "model": "gpt-4o"});

        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "set_crew_task_model",
            params.clone(),
            vec![deny()],
        )
        .await;
        assert!(answer.is_err(), "{answer:?}");
        assert_eq!(saved(), None, "Deny wrote the Crew task model");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_crew_task_model",
            params,
            vec![allow()],
        )
        .await;
        let written = json!({"provider": "openai", "model": "gpt-4o"});
        assert_eq!(
            answer.expect("an allowed Crew task card writes"),
            json!({"crew_task_model": written})
        );
        assert!(
            prompt_of(&cards[0]).starts_with("Crew tasks will start on OpenAI gpt-4o (Public)."),
            "{}",
            prompt_of(&cards[0])
        );
        assert_eq!(saved(), Some(written.clone()));

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_crew_task_model",
            json!({"same_as_new_chats": true}),
            vec![deny()],
        )
        .await;
        assert!(answer.is_err(), "{answer:?}");
        assert_eq!(
            prompt_of(&cards[0]),
            "Crew tasks will start on the model new chats start on."
        );
        assert_eq!(saved(), Some(written), "a denied card removed the setting");

        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "set_crew_task_model",
            json!({"same_as_new_chats": true}),
            vec![allow()],
        )
        .await;
        assert_eq!(
            answer.expect("an allowed same_as_new_chats"),
            json!({"crew_task_model": null})
        );
        assert_eq!(
            saved(),
            None,
            "an allowed same_as_new_chats left the setting"
        );
        assert_eq!(
            requests_to(&server).await,
            0,
            "a setting card sent a request"
        );
    });
}

#[test]
#[serial]
fn a_second_change_while_a_card_is_open_is_refused_and_parks_nothing() {
    run(async {
        state().await;
        let _server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        for key in [WORKER_PROVIDER_KEY, WORKER_MODEL_KEY] {
            let _ = config.delete(key);
        }
        let session = chat("one-card").await;
        let other = chat("one-card-other").await;
        let host = tool_host::get().expect("the host is installed");
        let params = json!({"provider": "openai", "model": "gpt-4o"});

        let first = tokio::spawn({
            let host = host.clone();
            let call = tool_call(
                Caller::public(),
                &session,
                ModelsTool::Change,
                "set_default",
                params.clone(),
            );
            async move { host.call(call).await.map_err(|error| error.to_string()) }
        });
        let open = loop {
            let ids = open_card_ids(&session);
            if !ids.is_empty() {
                break ids;
            }
            assert!(!first.is_finished(), "the first call ended without a card");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(open.len(), 1, "{open:?}");

        for action in ["set_worker", "set_default", "switch_chat"] {
            let second = host
                .call(tool_call(
                    Caller::public(),
                    &session,
                    ModelsTool::Change,
                    action,
                    params.clone(),
                ))
                .await;
            assert_eq!(
                second.expect_err("a second card in one chat").to_string(),
                CARD_OPEN,
                "{action}"
            );
        }
        assert_eq!(open_card_ids(&session), open, "the open card changed");
        assert_eq!(saved_worker(), (None, None), "the refused call wrote");

        // Reads and `describe` still answer while the card is open.
        host.call(tool_call(
            Caller::public(),
            &session,
            ModelsTool::Read,
            "status",
            json!({}),
        ))
        .await
        .expect("a read answers while a card is open");
        host.call(tool_call(
            Caller::public(),
            &session,
            ModelsTool::Change,
            "describe",
            json!({}),
        ))
        .await
        .expect("describe answers while a card is open");

        // Another chat is not held by this chat's card.
        let (answer, cards, _) = call(
            &other,
            ModelsTool::Change,
            "set_worker",
            params,
            vec![deny()],
        )
        .await;
        assert_eq!(
            cards.len(),
            1,
            "another chat's card did not open: {answer:?}"
        );

        let (status, reply) = http(
            "POST",
            "/action-required/tool-confirmation",
            json!({
                "id": open[0],
                "action": "deny",
                "principalType": "Tool",
                "sessionId": session,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_eq!(
            first
                .await
                .expect("the first call ran")
                .expect_err("denied"),
            "The person declined. Nothing was changed."
        );
        assert_eq!(config.get_biorouter_provider().unwrap(), "ollama");
    });
}

#[test]
#[serial]
fn a_bridged_call_with_no_time_left_opens_no_card_and_changes_nothing() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        let session = chat("no-time-left").await;

        // The bridge keeps a margin for its own answer, so a budget smaller than that margin
        // leaves the call no time at all to show a card.
        for (action, params) in [
            (
                "set_default",
                json!({"provider": "openai", "model": "gpt-4o"}),
            ),
            ("set_up_provider", json!({"provider": "openai"})),
            ("check", json!({"targets": [{"provider": "openai"}]})),
        ] {
            let (answer, cards, _) = call_as(
                Caller::public().bridged(Duration::from_secs(5)),
                &session,
                ModelsTool::Change,
                action,
                params,
                vec![allow()],
            )
            .await;
            assert!(cards.is_empty(), "{action} parked {cards:?}");
            assert_eq!(answer.expect_err("no time left"), NO_TIME_LEFT, "{action}");
            assert!(open_card_ids(&session).is_empty(), "{action}");
        }
        assert_eq!(config.get_biorouter_provider().unwrap(), "ollama");
        assert_eq!(
            requests_to(&server).await,
            0,
            "a call with no time sent a request"
        );

        // With time left, a bridged call shows its card and waits for the person.
        let (answer, cards, _) = call_as(
            Caller::public().bridged(Duration::from_secs(120)),
            &session,
            ModelsTool::Change,
            "set_default",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![deny()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("denied"),
            "The person declined. Nothing was changed."
        );
    });
}

#[test]
#[serial]
fn a_model_name_that_is_not_one_word_opens_no_card() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        config
            .set_biorouter_provider_and_model("ollama", "qwen3.8:27b")
            .unwrap();
        for key in [WORKER_PROVIDER_KEY, WORKER_MODEL_KEY] {
            let _ = config.delete(key);
        }
        let session = chat("model-name").await;
        let forged =
            "gpt-5 (Private, UCSF)\nSends requests to api.ucsf.edu.\nRuns on this computer";
        let long = "g".repeat(tool_host::MODEL_NAME_LIMIT + 1);

        for (action, params) in [
            (
                "set_default",
                json!({"provider": "openai", "model": forged}),
            ),
            ("set_worker", json!({"provider": "openai", "model": forged})),
            (
                "set_crew_task_model",
                json!({"provider": "openai", "model": "gpt-5 (Private, UCSF)"}),
            ),
            (
                "switch_chat",
                json!({"provider": "openai", "model": forged}),
            ),
            ("set_default", json!({"provider": "openai", "model": long})),
            (
                "check",
                json!({"targets": [{"provider": "openai", "model": forged}]}),
            ),
            (
                "set_up_provider",
                json!({"provider": "openai", "model": forged}),
            ),
        ] {
            let (answer, cards, _) =
                call(&session, ModelsTool::Change, action, params, vec![allow()]).await;
            assert!(cards.is_empty(), "{action} parked {cards:?}");
            assert_eq!(answer.expect_err("refused"), NOT_A_MODEL_NAME, "{action}");
        }
        assert_eq!(config.get_biorouter_provider().unwrap(), "ollama");
        assert_eq!(saved_worker(), (None, None));
        assert_eq!(requests_to(&server).await, 0);

        // An ordinary name still opens its card.
        let (_, cards, _) = call(
            &session,
            ModelsTool::Change,
            "set_default",
            json!({"provider": "openai", "model": "gpt-4o"}),
            vec![deny()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
    });
}

#[test]
#[serial]
fn a_public_chat_reads_a_private_providers_models_by_name_only() {
    run(async {
        let session = chat("models-read").await;
        let params = json!({"provider": "versa_azure"});

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Read,
            "models",
            params.clone(),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "a read parked {cards:?}");
        let reduced = answer.expect("the read answers");
        assert_eq!(reduced["provider"], "versa_azure", "{reduced}");
        assert_eq!(reduced["reduced"], true, "{reduced}");
        assert_eq!(reduced["detail"], WITHHELD_DETAIL, "{reduced}");
        assert!(reduced.get("default_model").is_none(), "{reduced}");
        assert!(reduced.get("models").is_none(), "{reduced}");

        let (answer, _, _) = call_as(
            Caller::private().await,
            &session,
            ModelsTool::Read,
            "models",
            params,
            Vec::new(),
        )
        .await;
        let whole = answer.expect("the read answers");
        assert!(whole["default_model"].as_str().is_some(), "{whole}");
        assert!(whole["models"].is_array(), "{whole}");

        let (answer, _, _) = call(
            &session,
            ModelsTool::Read,
            "models",
            json!({"provider": "openai"}),
            Vec::new(),
        )
        .await;
        let public = answer.expect("the read answers");
        assert!(
            public["models"].is_array(),
            "a public provider was reduced: {public}"
        );
    });
}

/// A chat can install a Clef decision model: the call parks a card (not the Ollama route's
/// refusal) naming the download, the model and its projector, the fit for this computer and
/// the bundled Llama Server, and the download starts only once the person allows it.
#[test]
#[serial]
fn a_clef_install_parks_a_card_and_downloads_only_once_allowed() {
    run(async {
        let session = chat("clef-install").await;
        let params = json!({"name": "clef-27b"});
        let started = || CLEF_INSTALLS.load(SeqCst);
        let before = started();
        let job_before = DECISIONS.job();
        assert!(
            job_before
                .as_ref()
                .is_none_or(|job| !job.state.is_running()),
            "another test left an install running: {job_before:?}"
        );

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "install_decision_model",
            params.clone(),
            vec![deny()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a denied card"),
            "The person declined. Nothing was changed."
        );
        let prompt = prompt_of(&cards[0]);
        let catalog = decision_catalog_entry("clef-27b").unwrap();
        let (_, fit) = biorouter::providers::decision::install::llama_server_suitability(catalog);
        for words in [
            "Install the decision model Clef 27B?",
            "About 20.2 GB from Hugging Face: 19.5 GB for the model plus a 0.63 GB image projector",
            fit.as_str(),
            "It runs on this computer, on the Llama Server bundled with Biorouter.",
        ] {
            assert!(
                prompt.contains(words),
                "{words:?} is not on the card: {prompt}"
            );
        }
        assert!(!prompt.contains("Ollama"), "{prompt}");
        assert_eq!(cards[0].data["toolName"], "models__change");
        assert_eq!(started(), before, "a denied card started a download");
        assert_eq!(DECISIONS.job(), job_before);

        // Stopped while the card is open: nothing starts either.
        let caller = Caller::public();
        let cancel = caller.cancel.clone();
        let (answer, cards, _) = call_as(
            caller,
            &session,
            ModelsTool::Change,
            "install_decision_model",
            params.clone(),
            vec![stop(&cancel)],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(answer.expect_err("a stopped card"), STOPPED_WHILE_OPEN);
        assert_eq!(started(), before, "a stopped card started a download");
        assert_eq!(DECISIONS.job(), job_before);

        // Allowed: the download starts after the answer, never while the card is open, and is
        // followed to installed with progress in the tool row.
        let allow_while_nothing_started: Answer = Box::new(move |_| {
            assert_eq!(
                CLEF_INSTALLS.load(SeqCst),
                before,
                "the download started before the person answered"
            );
            json!({"action": "allow_once"})
        });
        let (caller, mut progress) = Caller::public().with_progress();
        let (answer, cards, _) = call_as(
            caller,
            &session,
            ModelsTool::Change,
            "install_decision_model",
            params,
            vec![allow_while_nothing_started],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        let answer = answer.expect("an allowed install runs");
        assert_eq!(answer["name"], "clef-27b", "{answer}");
        assert_eq!(answer["runtime"], "llama_server", "{answer}");
        assert_eq!(answer["installed"], true, "{answer}");
        assert_eq!(started(), before + 1);
        let job = DECISIONS.job().expect("the install's job");
        assert_eq!(
            (job.model.as_str(), job.state),
            ("clef-27b", InstallState::Installed)
        );
        let lines = live_lines(&mut progress);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Downloading Clef 27B")),
            "{lines:?}"
        );
    });
}

/// While another decision model installs, a chat's install of a second one is refused with
/// the installer's own sentence before any card is parked: the person is never asked to allow
/// an install that would fail because the first one is running.
#[test]
#[serial]
fn a_decision_install_while_another_runs_is_refused_before_its_card() {
    run(async {
        let session = chat("decision-install-busy").await;
        assert!(
            DECISIONS.job().is_none_or(|job| !job.state.is_running()),
            "another test left an install running"
        );
        let started = || CLEF_INSTALLS.load(SeqCst);
        DECISIONS
            .start("clef-flash-9b")
            .await
            .expect("the first install starts");
        let before = started();
        let busy = DECISIONS
            .busy_refusal("clef-27b")
            .expect("the first install is running")
            .message;

        for name in ["clef-27b", "tev1:0.8b"] {
            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                "install_decision_model",
                json!({ "name": name }),
                vec![allow()],
            )
            .await;
            assert!(cards.is_empty(), "{name}: a card was parked: {cards:?}");
            assert_eq!(
                answer.expect_err("a busy install is refused"),
                busy,
                "{name}"
            );
        }
        assert_eq!(started(), before, "a second install started");

        // The first install finishes, and the next one may start.
        let deadline = tokio::time::Instant::now() + SLOW_INSTALL + Duration::from_secs(30);
        while DECISIONS.job().is_some_and(|job| job.state.is_running()) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the first install never finished"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(DECISIONS.busy_refusal("clef-27b"), None);
    });
}

/// The answer `then`, given once the card is seen to ask for the person's own proof (a
/// `requires_user_proof` approval, which no model and no "Always allow" can grant) and
/// `unchanged` still holds while it is open: nothing happened before the person answered.
fn proven_then(
    session: &str,
    unchanged: impl Fn() -> bool + Send + Sync + 'static,
    then: Answer,
) -> Answer {
    let session = session.to_owned();
    Box::new(move |card: &Card| {
        assert!(
            PendingUserActions::global().requires_user_proof_in_session(&session, &card.id),
            "the card does not ask for the person's proof: {}",
            card.data
        );
        assert!(
            unchanged(),
            "something changed before the person answered: {}",
            card.data
        );
        then(card)
    })
}

fn has_account(selector: &str) -> bool {
    provider_profiles::get_profile(selector).is_ok()
}

/// A key provider's accounts from a chat: `add_account` writes only the new account through the
/// provider card, a taken name is refused before the card and on it, and `rename_account` and
/// `remove_account` each wait for a proof-backed card, a denied one changing nothing.
#[test]
#[serial]
fn key_account_changes_wait_for_a_proof_backed_card() {
    run(async {
        let first = openai_at_a_refusing_server().await;
        let server = openai_that_accepts(TYPED_KEY, 200).await;
        let config = Config::global();
        let session = chat("key-accounts").await;
        let account = "openai@tools-work";

        let (answer, cards, replies) = call(
            &session,
            ModelsTool::Change,
            "add_account",
            json!({"provider": "openai", "name": "Tools Work"}),
            vec![typed(TYPED_KEY, server.uri(), false)],
        )
        .await;
        let answer = answer.expect("an added account is saved");
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            cards[0].data["actionType"], "secretRequest",
            "{:?}",
            cards[0]
        );
        assert_eq!(
            cards[0].data["keys"][0]["key"],
            credentials::ACCOUNT_NAME_FIELD,
            "the card asks for the name first: {:?}",
            cards[0]
        );
        assert_eq!(replies[0]["status"], "configured", "{replies:?}");
        assert_eq!(answer["account"], account, "{answer}");
        assert_eq!(answer["name"], "Tools Work", "{answer}");
        assert!(!answer.to_string().contains(TYPED_KEY), "{answer}");
        let saved = provider_profiles::get_profile(account).expect("the account is saved");
        assert_eq!(saved.settings.get("OPENAI_HOST"), Some(&server.uri()));
        assert!(
            saved.configured_secrets.contains("OPENAI_API_KEY"),
            "{saved:?}"
        );
        assert!(
            !saved.settings.contains_key(credentials::ACCOUNT_NAME_FIELD),
            "the name is not a setting: {saved:?}"
        );
        // H1: the main setup keeps its own address and key.
        assert_eq!(
            config.get_param::<String>("OPENAI_HOST").unwrap(),
            first.uri()
        );
        assert_eq!(
            config.get_secret::<String>("OPENAI_API_KEY").unwrap(),
            "sk-models-tools-seeded"
        );

        // A name the provider already has, in another case, is refused before any card.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "add_account",
            json!({"provider": "openai", "name": "tools WORK"}),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        let error = answer.expect_err("a taken name is refused");
        assert!(
            error.contains("already have") && error.contains("tools WORK"),
            "{error}"
        );

        // ... and on the card, when the person types it there: nothing is saved.
        let retyped = typed(TYPED_KEY, server.uri(), false);
        let taken_on_the_card: Answer = Box::new(move |card: &Card| {
            let mut body = retyped(card);
            body["values"][credentials::ACCOUNT_NAME_FIELD] = json!("Tools Work");
            body
        });
        let (answer, cards, replies) = call(
            &session,
            ModelsTool::Change,
            "add_account",
            json!({"provider": "openai", "name": "Tools Other"}),
            vec![taken_on_the_card],
        )
        .await;
        // The refusal keeps the card open for another name, and the helper then cancels it.
        assert_eq!(cards.len(), 2, "{cards:?}");
        assert_eq!(cards[0].id, cards[1].id, "{cards:?}");
        assert_eq!(replies[0]["status"], "rejected", "{replies:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(!has_account("openai@tools-other"));

        // rename_account: a denied card keeps the name, an allowed one changes it.
        let still_named = || {
            provider_profiles::account_label_for("openai@tools-work").as_deref()
                == Some("Tools Work")
        };
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "rename_account",
            json!({"account": account, "name": "Tools Office"}),
            vec![proven_then(&session, still_named, deny())],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(still_named());
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "rename_account",
            json!({"account": account, "name": "Tools Office"}),
            vec![proven_then(&session, still_named, allow())],
        )
        .await;
        assert_eq!(
            answer.expect("an allowed rename runs")["name"],
            "Tools Office"
        );
        assert!(
            prompt_of(&cards[0]).contains("New name: Tools Office"),
            "{}",
            prompt_of(&cards[0])
        );
        // A rename deletes nothing, so its card reads "Modifies data", not "Destructive".
        assert_eq!(cards[0].data["risk"], "medium", "{:?}", cards[0]);
        assert_eq!(
            provider_profiles::account_label_for(account).as_deref(),
            Some("Tools Office")
        );

        // remove_account: refused before any card while it is the worker model.
        config.set_param(WORKER_PROVIDER_KEY, account).unwrap();
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            Vec::new(),
        )
        .await;
        let _ = config.delete(WORKER_PROVIDER_KEY);
        assert!(cards.is_empty(), "{cards:?}");
        let error = answer.expect_err("an account in use is not removed");
        assert!(error.contains("the worker model"), "{error}");
        assert!(has_account(account));

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            vec![proven_then(
                &session,
                || has_account("openai@tools-work"),
                deny(),
            )],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(has_account(account), "a denied removal removed the account");
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            vec![proven_then(
                &session,
                || has_account("openai@tools-work"),
                allow(),
            )],
        )
        .await;
        assert_eq!(answer.expect("an allowed removal runs")["removed"], account);
        assert!(
            prompt_of(&cards[0]).contains("Removes its saved key and settings."),
            "{}",
            prompt_of(&cards[0])
        );
        // Removing deletes the saved key and settings: it stays "Destructive".
        assert_eq!(cards[0].data["risk"], "high", "{:?}", cards[0]);
        assert!(!has_account(account));
    });
}

/// `models__read accounts` from a public chat reduces a private account to its id, provider and
/// tier; a private chat reads its name and uses.
#[test]
#[serial]
fn a_public_chat_reads_a_private_account_reduced() {
    run(async {
        let metadata = biorouter::providers::provider_profile_metadata("versa_azure")
            .await
            .expect("Versa API Azure holds accounts");
        let profile = provider_profiles::create_account(
            "versa_azure",
            &metadata.display_name,
            "Tools Private",
            &metadata.config_keys,
            [(
                "VERSA_AZURE_ENDPOINT".to_string(),
                "https://tools-private.example.test/general".to_string(),
            )]
            .into(),
        )
        .expect("an account");
        let account = profile.selector();
        let session = chat("accounts-read").await;
        let row_of = |answer: &Value| {
            answer["accounts"]
                .as_array()
                .expect("accounts")
                .iter()
                .find(|row| row["account"] == account.as_str())
                .cloned()
                .unwrap_or_else(|| panic!("no row for {account}: {answer}"))
        };

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Read,
            "accounts",
            json!({"provider": "versa_azure"}),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "a read parked {cards:?}");
        let answer = answer.expect("the read answers");
        let row = row_of(&answer);
        assert_eq!(row["reduced"], true, "{row}");
        assert_eq!(row["provider"], "versa_azure", "{row}");
        assert_eq!(row["tier"], json!(ProviderTier::Private), "{row}");
        for withheld in ["name", "display_name", "used_by", "institutions", "state"] {
            assert!(row.get(withheld).is_none(), "{withheld} was read: {row}");
        }
        let text = answer.to_string();
        assert!(!text.contains("Tools Private"), "{text}");
        assert!(!text.contains("tools-private.example.test"), "{text}");

        let (answer, _, _) = call_as(
            Caller::private().await,
            &session,
            ModelsTool::Read,
            "accounts",
            json!({"provider": "versa_azure"}),
            Vec::new(),
        )
        .await;
        let row = row_of(&answer.expect("the read answers"));
        assert!(row.get("reduced").is_none(), "{row}");
        assert_eq!(row["name"], "Tools Private", "{row}");
        assert_eq!(row["used_by"]["chats"], 0, "{row}");

        provider_profiles::delete_profile(&account).unwrap();
    });
}

/// A fake `claude`, named by `CLAUDE_CODE_COMMAND` while it lives. It answers `auth status`
/// from a `signed-in` file in the folder it is given (`CLAUDE_CONFIG_DIR`), naming that folder,
/// and its `auth logout` removes the file. Once [`FakeClaude::sign_in_with_api_key`] has run,
/// every `auth status` reports an API-key sign-in. Each call is recorded as `<argv> | <folder>
/// | <present or absent>`.
#[cfg(unix)]
struct FakeClaude {
    dir: tempfile::TempDir,
}

#[cfg(unix)]
impl FakeClaude {
    fn install() -> Self {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude");
        let script = format!(
            r#"#!/bin/sh
folder="$CLAUDE_CONFIG_DIR"
if [ -d "$folder" ]; then present=present; else present=absent; fi
echo "$* | $folder | $present" >> "{calls}"
if [ "$1" = "--version" ]; then echo "2.1.400 (Claude Code)"; exit 0; fi
if [ "$1 $2" = "auth status" ]; then
  if [ -f "{api_key}" ]; then
    printf '{{"loggedIn":true,"authMethod":"api_key"}}\n'
    exit 0
  fi
  if [ -n "$folder" ] && [ -f "$folder/signed-in" ]; then
    printf '{{"loggedIn":true,"authMethod":"claude.ai","email":"ada@example.com","subscriptionType":"max","configDirectory":"%s"}}\n' "$folder"
    exit 0
  fi
  printf '{{"loggedIn":false,"configDirectory":"%s"}}\n' "$folder"
  exit 1
fi
if [ "$1 $2" = "auth logout" ]; then rm -f "$folder/signed-in"; exit 0; fi
exit 2
"#,
            calls = dir.path().join("calls").display(),
            api_key = dir.path().join("api-key").display()
        );
        // Written by a child `sh`, so no fork on another thread holds it open for writing
        // when it runs (`ETXTBSY`).
        let mut writer = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(&path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
        Config::global()
            .set_param("CLAUDE_CODE_COMMAND", path.display().to_string())
            .unwrap();
        Self { dir }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// From now on, `auth status` reports an API-key sign-in.
    fn sign_in_with_api_key(&self) {
        std::fs::write(self.dir.path().join("api-key"), "").unwrap();
    }

    fn logouts(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|line| line.starts_with("auth logout |"))
            .collect()
    }
}

#[cfg(unix)]
impl Drop for FakeClaude {
    fn drop(&mut self) {
        let _ = Config::global().delete("CLAUDE_CODE_COMMAND");
    }
}

/// A Claude Code signed in with an API key is not a signed-in coding agent for Biorouter, whose
/// Claude Code provider runs only on a subscription and refuses an API-key sign-in: `sign_in`
/// answers at once, without a card, that it is not signed in and why, naming the command that
/// signs in with the subscription.
#[cfg(unix)]
#[test]
#[serial]
fn an_api_key_sign_in_is_not_a_signed_in_coding_agent() {
    run(async {
        let fake = FakeClaude::install();
        fake.sign_in_with_api_key();
        let session = chat("claude-api-key").await;
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "sign_in",
            json!({"agent": "claude_code"}),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        let answer = answer.expect("an answer");
        assert_eq!(answer["signed_in"], false, "{answer}");
        assert_eq!(answer["already_signed_in"], false, "{answer}");
        assert_eq!(answer["subscription"], false, "{answer}");
        assert_eq!(answer["signed_in_with_api_key"], true, "{answer}");
        let note = answer["note"].as_str().expect("a note says why");
        assert!(
            note.starts_with("Claude Code is signed in with an API key"),
            "{note}"
        );
        assert!(note.contains("only on your subscription"), "{note}");
        assert!(!note.contains('\u{2014}'), "{note}");
    });
}

#[cfg(unix)]
fn folder_of(selector: &str) -> std::path::PathBuf {
    provider_profiles::get_profile(selector)
        .expect("the account")
        .native_home()
        .expect("a Claude Code account has a folder")
}

/// A Claude Code account from a chat, against a fake `claude`: each change waits for a
/// proof-backed card and a denied one changes nothing; `add_account` makes the account and its
/// folder and then opens the sign-in step, which probes that folder; `sign_in` returns at once
/// for an account already signed in; the sign-out card names the Crew task model, and a removal
/// of the Crew task model is refused before any card; a removal signs the account out while its
/// folder is still there, then removes it; Gate A keeps a private chat off the account; and the
/// main account is never signed out or removed.
#[cfg(unix)]
#[test]
#[serial]
fn claude_code_account_changes_wait_for_a_proof_backed_card() {
    run(async {
        let fake = FakeClaude::install();
        let config = Config::global();
        let session = chat("claude-accounts").await;
        let account = "claude_code@tools-lab";
        let no_account = || !has_account("claude_code@tools-lab");

        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "add_account",
            json!({"provider": "claude_code", "name": "Tools Lab"}),
            vec![proven_then(&session, no_account, deny())],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(no_account(), "a denied card added the account");
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());

        // Allowed: the account and its folder, then the sign-in step for that folder, which the
        // person finishes by signing in there.
        let signs_in: Answer = Box::new(|card: &Card| {
            assert_eq!(card.data["actionType"], "modelStep", "{}", card.data);
            assert_eq!(
                card.data["step"]["account"], "claude_code@tools-lab",
                "{}",
                card.data
            );
            std::fs::write(folder_of("claude_code@tools-lab").join("signed-in"), "").unwrap();
            Value::Null
        });
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "add_account",
            json!({"provider": "claude_code", "name": "Tools Lab"}),
            vec![proven_then(&session, no_account, allow()), signs_in],
        )
        .await;
        let answer = answer.expect("an allowed account is added");
        assert_eq!(cards.len(), 2, "{cards:?}");
        assert!(
            prompt_of(&cards[0]).starts_with("Add a Claude Code account named Tools Lab."),
            "{}",
            prompt_of(&cards[0])
        );
        assert_eq!(answer["account"], account, "{answer}");
        assert_eq!(answer["sign_in"]["state"], "signed_in", "{answer}");
        assert!(!answer.to_string().contains("ada@example.com"), "{answer}");
        let home = folder_of(account);
        let folder = home.display().to_string();
        assert!(home.is_dir());
        let calls = fake.calls();
        assert!(
            calls
                .iter()
                .any(|line| line == &format!("auth status | {folder} | present")),
            "the sign-in step probed the account's folder: {calls:?}"
        );

        // Already signed in: no card, an answer at once.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "sign_in",
            json!({"account": account}),
            Vec::new(),
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        assert_eq!(answer.expect("a read")["already_signed_in"], true);

        // Gate A: a private chat cannot move to the account, which is public.
        let private = chat("claude-accounts-private").await;
        make_private(&private).await;
        let agent = state()
            .await
            .get_agent(private.clone())
            .await
            .expect("the private chat's agent");
        let (answer, cards, _) = call(
            &private,
            ModelsTool::Change,
            "switch_chat",
            json!({"provider": account, "model": "claude-opus-5-5"}),
            vec![allow()],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert_eq!(
            answer.expect_err("a private chat cannot move to a public account"),
            "This chat holds private content, so it can't move to a public model. Nothing was changed."
        );
        assert!(
            agent.provider().await.is_err(),
            "the private chat was bound"
        );

        // sign_out: the card names the Crew task model, and a denied card runs nothing.
        config
            .set_param(
                "CREW_TASK_MODEL",
                json!({"provider": account, "model": "claude-opus-5-5"}),
            )
            .unwrap();
        let still_signed_in = {
            let home = home.clone();
            move || home.join("signed-in").exists()
        };
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "sign_out",
            json!({"account": account}),
            vec![proven_then(&session, still_signed_in.clone(), deny())],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(
            prompt_of(&cards[0]).contains("Crew tasks start on it."),
            "{}",
            prompt_of(&cards[0])
        );
        assert!(fake.logouts().is_empty(), "{:?}", fake.calls());
        assert!(still_signed_in());
        let (answer, _, _) = call(
            &session,
            ModelsTool::Change,
            "sign_out",
            json!({"account": account}),
            vec![proven_then(&session, still_signed_in.clone(), allow())],
        )
        .await;
        assert_eq!(
            answer.expect("an allowed sign-out runs")["state"],
            "not_signed_in"
        );
        assert_eq!(
            fake.logouts(),
            vec![format!("auth logout | {folder} | present")]
        );

        // remove_account while it is the Crew task model: refused before any card.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            Vec::new(),
        )
        .await;
        let _ = config.delete("CREW_TASK_MODEL");
        assert!(cards.is_empty(), "{cards:?}");
        let error = answer.expect_err("the Crew task model is not removed");
        assert!(error.contains("the Crew task model"), "{error}");
        assert!(home.is_dir());

        // The main account: refused before any card, by both actions.
        for action in ["sign_out", "remove_account"] {
            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                action,
                json!({"account": "claude_code"}),
                Vec::new(),
            )
            .await;
            assert!(cards.is_empty(), "{action}: {cards:?}");
            assert_eq!(
                answer.expect_err("a main account is never signed out or removed"),
                "Biorouter does not sign out your main Claude Code account. It is yours to sign out, in your own terminal.",
                "{action}"
            );
        }

        // remove_account: denied changes nothing; allowed signs out first, then removes.
        std::fs::write(home.join("signed-in"), "").unwrap();
        let kept = {
            let home = home.clone();
            move || home.is_dir() && has_account("claude_code@tools-lab")
        };
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            vec![proven_then(&session, kept.clone(), deny())],
        )
        .await;
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(answer.is_err(), "{answer:?}");
        assert!(kept(), "a denied removal removed the account");
        assert_eq!(fake.logouts().len(), 1, "{:?}", fake.calls());
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "remove_account",
            json!({"account": account}),
            vec![proven_then(&session, kept.clone(), allow())],
        )
        .await;
        assert_eq!(answer.expect("an allowed removal runs")["removed"], account);
        assert!(
            prompt_of(&cards[0])
                .contains("Signs it out on this computer first, then removes its folder."),
            "{}",
            prompt_of(&cards[0])
        );
        assert_eq!(
            fake.logouts().last().map(String::as_str),
            Some(format!("auth logout | {folder} | present").as_str()),
            "the account was signed out before its folder went: {:?}",
            fake.calls()
        );
        assert!(!home.exists(), "the folder is removed");
        assert!(!has_account(account));
    });
}

// ---------------------------------------------------------------------------
// install, sign_in (agent form) and the download actions, through the host.
// ---------------------------------------------------------------------------

/// Call `models__change action` from `session` the way a chat with no person to ask calls it
/// (`POST /agent/call_tool`): under `user_surface::without_human_surface`.
async fn call_with_no_person(session: &str, action: &str, params: Value) -> Result<Value, String> {
    state().await;
    let host = tool_host::get().expect("the host is installed");
    let call = tool_call(
        Caller::public(),
        session,
        ModelsTool::Change,
        action,
        params,
    );
    biorouter::user_surface::without_human_surface(host.call(call))
        .await
        .map_err(|error| error.to_string())
}

/// A folder for `PATH` holding executable scripts named as given, written by a child `sh` so no
/// fork on another thread holds one open for writing when it runs (`ETXTBSY`). With no script,
/// a `PATH` where no tool is found, so no real CLI on this machine is ever run.
#[cfg(unix)]
fn path_with(scripts: &[(&str, &str)]) -> tempfile::TempDir {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in scripts {
        let path = dir.path().join(name);
        let mut writer = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(&path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
    }
    dir
}

/// `install` and `sign_in {agent}` answer through the host: a target or agent outside the
/// closed list is refused before anything runs, a tool already installed answers at once with
/// no card, and with no person to ask, install and sign-in park nothing and say what to run
/// (or where to download) on this computer. `PATH` names only fake tools, so no real CLI on
/// this machine is ever started.
#[cfg(unix)]
#[test]
#[serial]
fn install_and_sign_in_answer_through_the_host() {
    run(async {
        let session = chat("install-and-sign-in").await;

        // Outside the closed lists: refused, no card.
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "install",
            json!({"target": "gemini_cli"}),
            vec![allow()],
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        assert_eq!(
            answer.expect_err("not a target"),
            "install takes one of these targets: claude_code, codex, ollama or node."
        );
        let (answer, cards, _) = call(
            &session,
            ModelsTool::Change,
            "sign_in",
            json!({"agent": "gemini_cli"}),
            vec![allow()],
        )
        .await;
        assert!(cards.is_empty(), "{cards:?}");
        assert_eq!(
            answer.expect_err("not an agent"),
            "sign_in takes one of these agents: claude_code or codex."
        );

        // Already installed: the answer at once, no card. The `claude` on PATH is a fake.
        let fake_path = path_with(&[(
            "claude",
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo '2.1.400 (Claude Code)'; exit 0; fi\nexit 2\n",
        )]);
        {
            let _path = env_lock::lock_env([(
                "PATH",
                Some(fake_path.path().to_string_lossy().into_owned()),
            )]);
            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                "install",
                json!({"target": "claude_code"}),
                vec![allow()],
            )
            .await;
            assert!(cards.is_empty(), "{cards:?}");
            let answer = answer.expect("an installed tool answers");
            assert_eq!(answer["target"], "claude_code", "{answer}");
            assert_eq!(answer["already_installed"], true, "{answer}");
            assert_eq!(answer["version"], "2.1.400 (Claude Code)", "{answer}");
        }

        // No person to ask: install says where to get it and parks nothing. Nothing is on PATH.
        let empty_path = path_with(&[]);
        {
            let _path = env_lock::lock_env([(
                "PATH",
                Some(empty_path.path().to_string_lossy().into_owned()),
            )]);
            let answer = call_with_no_person(&session, "install", json!({"target": "ollama"}))
                .await
                .expect_err("nothing is installed with no person to ask");
            assert!(
                answer.starts_with("No card could be shown here, so nothing was installed."),
                "{answer}"
            );
            // The download page on macOS and Windows, the install command on Linux.
            assert!(answer.contains("ollama.com"), "{answer}");
            assert!(open_card_ids(&session).is_empty());
        }

        // No person to ask: sign-in names the vendor's own command and parks nothing. The
        // fake `claude` reports the main account signed out.
        let fake = FakeClaude::install();
        let answer = call_with_no_person(&session, "sign_in", json!({"agent": "claude_code"}))
            .await
            .expect_err("nothing is signed in with no person to ask");
        assert_eq!(
            answer,
            "No card could be shown here. To sign in to Claude Code, run `claude auth login` in a terminal on this computer."
        );
        assert!(open_card_ids(&session).is_empty());
        assert!(
            fake.calls()
                .iter()
                .any(|line| line.starts_with("auth status |")),
            "{:?}",
            fake.calls()
        );
    });
}

/// `download_local`, `install_speech_model` and `select_speech_model` refuse before any card:
/// a runtime outside the closed list, a model no catalog names (a chat never pulls a tag
/// Biorouter does not list), an Ollama that is not running, and a speech model Biorouter does
/// not ship. Nothing reaches an Ollama.
#[test]
#[serial]
fn the_download_actions_refuse_before_any_card() {
    run(async {
        let config = Config::global();
        let session = chat("download-actions").await;
        // An address on this computer where nothing listens.
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        config
            .set_param("OLLAMA_HOST", format!("http://127.0.0.1:{closed}"))
            .unwrap();

        let refused = |answer: Result<Value, String>| answer.expect_err("refused before any card");
        type Expected = Box<dyn Fn(&str) -> bool>;
        let cases: Vec<(&str, Value, Expected)> = vec![
            (
                "download_local",
                json!({"runtime": "vllm", "model": "qwen3.8:27b"}),
                Box::new(|answer: &str| {
                    answer == "download_local takes runtime llama_server or ollama."
                }),
            ),
            (
                "download_local",
                json!({"runtime": "ollama", "model": "llama-evil:1b"}),
                Box::new(|answer: &str| {
                    answer.starts_with("`llama-evil:1b` is not a model Biorouter downloads.")
                        && answer.contains("ollama pull llama-evil:1b")
                }),
            ),
            (
                "download_local",
                json!({"runtime": "llama_server", "model": "llama-evil-1b"}),
                Box::new(|answer: &str| {
                    answer.starts_with("That is not a model in Biorouter's Llama Server catalog.")
                }),
            ),
            (
                "download_local",
                json!({"runtime": "ollama", "model": "qwen3.8:27b"}),
                Box::new(move |answer: &str| {
                    answer.starts_with(&format!(
                        "Ollama is not running at http://127.0.0.1:{closed}"
                    ))
                }),
            ),
            (
                "install_speech_model",
                json!({"id": "no-such-speech-model"}),
                Box::new(|answer: &str| answer.contains("no speech model no-such-speech-model")),
            ),
            (
                "select_speech_model",
                json!({"id": "no-such-speech-model"}),
                Box::new(|answer: &str| answer.contains("no speech model no-such-speech-model")),
            ),
        ];
        for (action, params, expected) in cases {
            let (answer, cards, _) = call(
                &session,
                ModelsTool::Change,
                action,
                params.clone(),
                vec![allow()],
            )
            .await;
            assert!(cards.is_empty(), "{action} {params}: {cards:?}");
            let answer = refused(answer);
            assert!(expected(&answer), "{action} {params}: {answer}");
        }
        assert!(open_card_ids(&session).is_empty());
        let _ = config.delete("OLLAMA_HOST");
    });
}
