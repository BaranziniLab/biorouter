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
//! - `remove_provider_key` removes the provider's saved key only after Allow;
//! - `switch_chat` for a chat the daemon cannot reach opens no card.
//!
//! **Offline**: the only provider it talks to is a loopback server that refuses every key.
//! **One runtime** and **its own binary**: the user-action digest, the host and the pending
//! actions are process-global.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::config::Config;
use biorouter::model_setup::tool_host::{self, ModelsTool, ModelsToolCall};
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::CallCapability;
use biorouter::session::session_manager::{SessionManager, SessionType};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use wiremock::matchers::any;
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

/// The daemon's state, made once, with the desktop's user-action digest and the Model setup
/// host installed, as `biorouterd agent` installs them.
async fn state() -> Arc<AppState> {
    STATE
        .get_or_init(|| async {
            let digest: [u8; 32] =
                <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
            biorouter_server::auth::install_user_action_digest(Some(digest));
            let state = AppState::new().await.expect("app state");
            biorouter_server::routes::models_tools::install(state.clone());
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

/// How each card is answered.
type Answer = Box<dyn Fn(&Card) -> Value + Send + Sync>;

fn allow() -> Answer {
    Box::new(|_| json!({"action": "allow_once"}))
}

fn deny() -> Answer {
    Box::new(|_| json!({"action": "deny"}))
}

/// Call `tool`'s `action` from `session`, answering each card it parks with the next of
/// `answers` through the route the card's kind uses. A card beyond `answers` is denied or
/// cancelled.
async fn call(
    session: &str,
    tool: ModelsTool,
    action: &str,
    params: Value,
    answers: Vec<Answer>,
) -> (Result<Value, String>, Vec<Card>, Vec<Value>) {
    state().await;
    let host = tool_host::get().expect("the host is installed");
    let call = ModelsToolCall {
        tool,
        action: action.to_owned(),
        params,
        session_id: session.to_owned(),
        tool_call_id: Some(format!("call-{}", uuid::Uuid::new_v4())),
        capability: CallCapability::public_enforced(),
        cancel: CancellationToken::new(),
        approvals: Arc::clone(PendingUserActions::global()),
        sessions: Arc::new(SessionManager::instance()),
    };
    let task =
        tokio::spawn(async move { host.call(call).await.map_err(|error| error.to_string()) });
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
            // A provider card the person must answer again stays parked under the same id.
            if replies.last().and_then(|reply| reply["status"].as_str()) == Some("rejected") {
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
            prompt.contains("New chats will start on OpenAI (Public)."),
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
fn a_refused_key_leaves_the_card_open_and_saves_nothing() {
    run(async {
        let server = openai_at_a_refusing_server().await;
        let config = Config::global();
        let _ = config.delete_secret("OPENAI_API_KEY");
        let session = chat("set-up").await;
        let address = server.uri();

        let typed = {
            let address = address.clone();
            move |card: &Card| {
                let mut values = serde_json::Map::new();
                for key in card.data["keys"].as_array().expect("keys") {
                    let name = key["key"].as_str().unwrap().to_owned();
                    let value = match key["hint"]["kind"].as_str() {
                        Some("secret") => Some(TYPED_KEY.to_string()),
                        _ if name == "OPENAI_HOST" => Some(address.clone()),
                        _ => key["hint"]["value"].as_str().map(str::to_owned),
                    };
                    if let Some(value) = value {
                        values.insert(name, json!(value));
                    }
                }
                json!({"values": values})
            }
        };
        let (answer, cards, replies) = call(
            &session,
            ModelsTool::Change,
            "set_up_provider",
            json!({"provider": "openai"}),
            // Typed once and refused, then the person closes the card.
            vec![Box::new(typed)],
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

        assert_eq!(replies[0]["status"], "rejected", "{:?}", replies);
        assert!(
            replies[0]["sentence"]
                .as_str()
                .unwrap_or_default()
                .starts_with("OpenAI did not accept this key"),
            "{:?}",
            replies[0]
        );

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
