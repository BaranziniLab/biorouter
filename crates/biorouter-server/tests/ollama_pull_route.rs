//! `POST /ollama/pull` on a daemon that HOLDS a user-action key (the desktop application's),
//! against a fake Ollama on loopback (models page design PR 5, live row L10's mock half).
//!
//! The route downloads a chat model into the Ollama on this computer, so it is the person's
//! decision every time and bounded on every side:
//! - a request without the person's proof is refused with a sentence, and nothing is sent;
//! - a name Biorouter's catalog does not list is refused before Ollama is asked anything;
//! - an `OLLAMA_HOST` on another computer is refused with no request sent there;
//! - a catalogued name with the proof streams Ollama's own progress lines to a final `success`.
//!
//! Its own binary, because the installed digest is a process-global `OnceLock` and the routes
//! read `OLLAMA_HOST` from the process environment. The keyless refusal is pinned by the
//! server's lib tests, which install no key. The developer's own `ollama serve` on 11434 is never
//! asked anything.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use biorouter_server::routes::ollama::PULL_NEEDS_USER;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

/// The user-action key the desktop app would hold. The daemon keeps only its digest.
const USER_KEY: &str = "ollama-pull-user-action-key";

/// Every `POST /api/pull` the fake Ollama received, by model name.
static PULLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Every request of any kind the fake Ollama received.
static REQUESTS: AtomicUsize = AtomicUsize::new(0);

fn install_the_desktop_key() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
        biorouter_server::auth::install_user_action_digest(Some(digest));
    });
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("X-User-Action", USER_KEY.parse().unwrap());
    assert!(
        biorouter_server::auth::is_user_action(&headers),
        "the digest this binary installs did not take, so the positive arm would measure a refusal"
    );
}

/// Starts the fake Ollama once, and returns its address.
fn fake_ollama() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let app = Router::new()
                    .route("/api/version", get(version))
                    .route("/api/pull", post(pull))
                    .route("/api/show", post(show))
                    .route("/api/ps", get(ps));
                axum::serve(listener, app).await.unwrap();
            });
        });
        format!("http://127.0.0.1:{port}")
    })
}

async fn version() -> Json<Value> {
    REQUESTS.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "version": "0.13.0" }))
}

/// Ollama's own stream: a manifest line, two progress lines, then `success`.
async fn pull(Json(body): Json<Value>) -> axum::response::Response {
    REQUESTS.fetch_add(1, Ordering::SeqCst);
    let name = body
        .get("model")
        .or_else(|| body.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    PULLS.lock().unwrap().push(name);
    let lines = [
        json!({ "status": "pulling manifest" }),
        json!({ "status": "pulling 1234", "digest": "sha256:1234", "total": 1000, "completed": 400 }),
        json!({ "status": "pulling 1234", "digest": "sha256:1234", "total": 1000, "completed": 1000 }),
        json!({ "status": "success" }),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    axum::response::Response::builder()
        .header("Content-Type", "application/x-ndjson")
        .body(Body::from(body))
        .unwrap()
}

async fn show(Json(_body): Json<Value>) -> Json<Value> {
    REQUESTS.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "capabilities": ["completion", "tools"],
        "model_info": { "general.architecture": "qwen3", "qwen3.context_length": 32768 },
    }))
}

async fn ps() -> Json<Value> {
    REQUESTS.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "models": [] }))
}

/// A model the catalog names: the first of the recommended pair.
fn catalogued() -> &'static str {
    biorouter::providers::decision::install::catalog_chat_pulls()[0].tag
}

async fn send(model: &str, proven: bool) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/ollama/pull")
        .header("Content-Type", "application/json");
    if proven {
        request = request.header("X-User-Action", USER_KEY);
    }
    let response = biorouter_server::routes::ollama::router()
        .oneshot(
            request
                .body(Body::from(json!({ "model": model }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn pulls() -> Vec<String> {
    PULLS.lock().unwrap().clone()
}

#[tokio::test]
#[serial]
async fn a_request_without_the_persons_proof_is_refused_and_pulls_nothing() {
    install_the_desktop_key();
    std::env::set_var("OLLAMA_HOST", fake_ollama());
    let before = REQUESTS.load(Ordering::SeqCst);
    let (status, body) = send(catalogued(), false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains(PULL_NEEDS_USER), "{body}");
    assert_eq!(
        REQUESTS.load(Ordering::SeqCst),
        before,
        "Ollama was asked something"
    );
}

#[tokio::test]
#[serial]
async fn a_name_the_catalog_does_not_list_is_refused_before_ollama_is_asked() {
    install_the_desktop_key();
    std::env::set_var("OLLAMA_HOST", fake_ollama());
    let before = REQUESTS.load(Ordering::SeqCst);
    let (status, body) = send("someone/else:latest", true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.contains("is not a model Biorouter downloads"),
        "{body}"
    );
    assert!(body.contains("ollama pull someone/else:latest"), "{body}");
    // It names what the catalog downloads, so the person can pick one.
    assert!(
        body.contains(biorouter::providers::ollama::OLLAMA_RECOMMENDED_MODELS[0].tag),
        "{body}"
    );
    assert_eq!(
        REQUESTS.load(Ordering::SeqCst),
        before,
        "Ollama was asked something"
    );
}

#[tokio::test]
#[serial]
async fn an_ollama_on_another_computer_is_refused_with_nothing_sent_there() {
    install_the_desktop_key();
    // A documentation address (TEST-NET-3): never routable, so a request there would hang.
    std::env::set_var("OLLAMA_HOST", "http://203.0.113.7:11434");
    let (status, body) = send(catalogued(), true).await;
    std::env::set_var("OLLAMA_HOST", fake_ollama());
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        body.contains("only into an Ollama on this computer"),
        "{body}"
    );
}

#[tokio::test]
#[serial]
async fn a_catalogued_model_streams_ollamas_progress_to_success() {
    install_the_desktop_key();
    std::env::set_var("OLLAMA_HOST", fake_ollama());
    let tag = catalogued();
    let before = pulls().len();
    let (status, body) = send(tag, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let lines: Vec<Value> = body
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect();
    assert_eq!(
        lines.last(),
        Some(&json!({ "status": "success" })),
        "{body}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.get("completed").and_then(Value::as_u64) == Some(400)),
        "{body}"
    );
    assert_eq!(&pulls()[before..], [tag.to_string()]);
}
