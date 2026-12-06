//! SD-22 on a keyless `biorouter serve` daemon: the person in the served page
//! may start, read and stop checks of public models on proof alone
//! (`provider_choice_proof`), and of private models only with private standing,
//! which on such a daemon is SD-10's operator tier. A caller holding only the
//! daemon secret starts and stops nothing, sees private rows and private job
//! details reduced, and does not see the page's job in `GET /active_work`.
//!
//! ⚠ **Its own test binary on purpose**: the user-action digest and the served
//! operator are process-global `OnceLock`s. Nothing here installs a digest,
//! which is exactly how `biorouter serve` starts its daemon.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use biorouter::config::Config;
use biorouter::privacy::ProviderTier;
use biorouter_server::auth::{install_served_operator, user_action_proof, UserActionProof};
use biorouter_server::routes::models::{private_check_refusal, CHECK_NEEDS_THE_PERSON};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRET: &str = "models-keyless-secret";
const BROWSER_TOKEN: &str = "8c1e3a5f7b9d2c4e6a8f0b1d3e5c7a9f";
const SEEDED_KEY: &str = "sk-models-keyless-seeded-4e2b8d6f1a3c";

/// A request shaped like one the served page's own script sends.
const SERVED_PAGE: &[(&str, &str)] = &[
    (
        "cookie",
        "biorouter_session=8c1e3a5f7b9d2c4e6a8f0b1d3e5c7a9f",
    ),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
];

const SECRET_ONLY: &[(&str, &str)] = &[];

/// A keyless serve daemon whose operator's model is `operator`, launched by a
/// launcher that declared (or did not declare) a user-action key.
async fn serve_daemon(operator: ProviderTier, launcher_declared_a_key: bool) -> Router {
    install_served_operator(BROWSER_TOKEN.to_string(), operator);
    biorouter_server::auth::adopt_served_operator_capability(operator);
    biorouter_server::launch::record_launch_state(launcher_declared_a_key);
    assert_eq!(
        user_action_proof(&axum::http::HeaderMap::new()),
        UserActionProof::NoKeyInstalled,
        "something in this binary installed a user-action digest"
    );
    biorouter::model_setup::observe_config_writes();
    let state: Arc<AppState> = AppState::new().await.expect("app state");
    biorouter_server::routes::models::routes(state.clone())
        .merge(biorouter_server::routes::active_work::routes(state))
        .layer(axum::middleware::from_fn_with_state(
            SECRET.to_string(),
            biorouter_server::auth::check_token,
        ))
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    pairs: &[(&str, &str)],
    body: Value,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    for (name, value) in pairs {
        builder = builder.header(*name, *value);
    }
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = tokio::time::timeout(
        Duration::from_secs(60),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("the response finished")
    .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// OpenAI (public) at a loopback server that never answers, so a job stays
/// running while it is read and stopped.
async fn seed_a_silent_openai() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(120)))
        .mount(&server)
        .await;
    let config = Config::global();
    config.set_param("OPENAI_HOST", server.uri()).unwrap();
    config
        .set_secret("OPENAI_API_KEY", &SEEDED_KEY.to_string())
        .unwrap();
    server
}

fn job_id(body: &str) -> String {
    let started: Value = serde_json::from_str(body).unwrap();
    started["job"]["id"].as_str().expect("a job id").to_string()
}

fn lists_a_model_check(body: &str) -> bool {
    let list: Value = serde_json::from_str(body).unwrap();
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["kind"] == "model_check")
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_served_person_checks_a_public_model_and_stops_it() {
    let app = serve_daemon(ProviderTier::Public, false).await;
    let _server = seed_a_silent_openai().await;

    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"targets": ["chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = job_id(&body);

    let (status, body) = call(
        &app,
        "GET",
        &format!("/models/checks/{id}"),
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["stopped"], json!(true), "{view}");
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_public_operators_page_is_refused_a_private_model_with_where_to_check_it() {
    let app = serve_daemon(ProviderTier::Public, false).await;
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"targets": ["chat/versa_azure"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        private_check_refusal("Versa API Azure", "chat/versa_azure")
    );
    assert!(body.contains("Biorouter app") && body.contains("biorouter models check"));

    // Check all leaves the private rows out and says so, rather than refusing.
    let _server = seed_a_silent_openai().await;
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"all": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let started: Value = serde_json::from_str(&body).unwrap();
    let checked: Vec<&str> = started["job"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|target| target["target"]["provider"].as_str().unwrap())
        .collect();
    assert!(checked.contains(&"openai"), "{started}");
    assert!(!checked.contains(&"versa_azure"), "{started}");
    let id = job_id(&body);
    let (status, _) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_private_operators_page_may_check_a_private_model() {
    let app = serve_daemon(ProviderTier::Private, false).await;
    // No Versa key is saved, so the check fails at its first step and sends
    // nothing anywhere; what is tested is that it was admitted.
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"targets": ["chat/versa_azure"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(&app, "GET", "/models/status", SERVED_PAGE, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let rows: Value = serde_json::from_str(&body).unwrap();
    let versa = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "chat/versa_azure")
        .unwrap();
    assert_eq!(versa["reduced"], json!(false), "{versa}");
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_secret_only_caller_starts_and_stops_nothing_and_sees_private_details_reduced() {
    let app = serve_daemon(ProviderTier::Private, false).await;
    let _server = seed_a_silent_openai().await;

    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SECRET_ONLY,
        json!({"targets": ["chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, CHECK_NEEDS_THE_PERSON);

    let (_, body) = call(&app, "GET", "/models/status", SECRET_ONLY, Value::Null).await;
    assert!(!body.contains(SEEDED_KEY));
    let rows: Value = serde_json::from_str(&body).unwrap();
    let versa = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "chat/versa_azure")
        .unwrap();
    assert_eq!(versa["reduced"], json!(true), "{versa}");

    // The page starts a job of a private target (its operator is Private) ...
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"targets": ["chat/versa_azure", "chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = job_id(&body);

    // ... which the secret-only caller reads reduced, cannot stop, and does not
    // see listed.
    let (status, body) = call(
        &app,
        "GET",
        &format!("/models/checks/{id}"),
        SECRET_ONLY,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let view: Value = serde_json::from_str(&body).unwrap();
    let versa = view["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["target"]["provider"] == "versa_azure")
        .unwrap();
    for step in versa["steps"].as_array().unwrap() {
        assert_eq!(
            step["sentence"],
            json!(biorouter::model_setup::WITHHELD_DETAIL),
            "{versa}"
        );
    }
    let (status, _) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        SECRET_ONLY,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, body) = call(&app, "GET", "/active_work", SECRET_ONLY, Value::Null).await;
    assert!(!lists_a_model_check(&body), "{body}");

    let (status, _) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_desktop_daemon_that_expected_a_key_refuses_the_page() {
    let app = serve_daemon(ProviderTier::Public, true).await;
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        SERVED_PAGE,
        json!({"targets": ["chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, CHECK_NEEDS_THE_PERSON);
}
