//! The Models page's routes on a daemon that holds a user-action key (the
//! desktop's): `GET /models/status`, `POST /models/checks`,
//! `GET /models/checks/{id}` and its cancel.
//!
//! - status names rows, states and addresses, and never a value;
//! - a secret-only caller sees private rows reduced; the user-action proof or a
//!   stated private `X-Caller-Provider` sees them whole;
//! - starting a check needs the proof, and the refusal is a sentence;
//! - a proven start returns a job, and its results arrive (from a loopback
//!   provider that rejects the key, so nothing leaves the machine);
//! - a job the page started is listed in `GET /active_work` only with the
//!   proof, and stops through `/models/checks/{id}/cancel`.
//!
//! ⚠ Its own binary: the user-action digest is a process-global `OnceLock`.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use biorouter::config::Config;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

const SECRET: &str = "models-routes-secret";
const USER_KEY: &str = "models-routes-user-action-key";
/// A throwaway key that must never appear in any response.
const SEEDED_KEY: &str = "sk-models-routes-seeded-5f3a9c1e7b2d";

#[derive(Clone, Copy, Debug)]
enum Caller {
    SecretOnly,
    StatedPrivate,
    Proof,
}

async fn daemon() -> Router {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    // As the daemon does at start.
    biorouter::model_setup::observe_config_writes();
    // Each test starts from Not checked. A setting written below does not
    // always drop the result an earlier test kept: wiremock hands a pooled
    // server back, so the address written can equal the one already saved,
    // and an unchanged value is no change.
    let _ = std::fs::remove_dir_all(biorouter::model_setup::store::Store::default().root());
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
    caller: Caller,
    body: Value,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    builder = match caller {
        Caller::SecretOnly => builder,
        Caller::StatedPrivate => builder.header("X-Caller-Provider", "versa_azure"),
        Caller::Proof => builder.header("X-User-Action", USER_KEY),
    };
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

/// OpenAI pointed at a loopback server that rejects every request, with a
/// throwaway key, and Versa (a private provider) given a throwaway key too.
async fn seed_providers() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(401).set_body_string(format!(
            "{{\"error\":{{\"message\":\"bad key {SEEDED_KEY}\"}}}}"
        )))
        .mount(&server)
        .await;
    let config = Config::global();
    config.set_param("OPENAI_HOST", server.uri()).unwrap();
    config
        .set_secret("OPENAI_API_KEY", &SEEDED_KEY.to_string())
        .unwrap();
    server
}

fn row<'a>(status: &'a Value, id: &str) -> &'a Value {
    status["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("no row {id} in {status}"))
}

async fn wait_done(app: &Router, id: &str, caller: Caller) -> Value {
    let started = Instant::now();
    loop {
        let (status, body) = call(
            app,
            "GET",
            &format!("/models/checks/{id}"),
            caller,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let view: Value = serde_json::from_str(&body).unwrap();
        if view["done"] == json!(true) {
            return view;
        }
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the check never finished: {view}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn status_names_rows_and_addresses_never_a_value() {
    let app = daemon().await;
    let server = seed_providers().await;
    let (status, body) = call(&app, "GET", "/models/status", Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.contains(SEEDED_KEY),
        "a key's value reached the status"
    );
    let status: Value = serde_json::from_str(&body).unwrap();
    let openai = row(&status, "chat/openai");
    assert_eq!(openai["display_name"], json!("OpenAI"));
    assert_eq!(openai["state"], json!("not_checked"), "{openai}");
    let host = server.uri().trim_start_matches("http://").to_string();
    assert_eq!(openai["destination"]["host"], json!(host), "{openai}");
    assert!(
        openai["destination"]["key_names"]
            .as_array()
            .unwrap()
            .contains(&json!("OPENAI_API_KEY")),
        "{openai}"
    );
    // Every section is present.
    for prefix in ["chat/", "agent/", "speech/"] {
        assert!(
            status["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"].as_str().unwrap().starts_with(prefix)),
            "no {prefix} row"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_private_row_is_reduced_without_private_standing() {
    let app = daemon().await;
    seed_providers().await;
    for (caller, reduced) in [
        (Caller::SecretOnly, true),
        (Caller::Proof, false),
        (Caller::StatedPrivate, false),
    ] {
        let (status, body) = call(&app, "GET", "/models/status", caller, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let status: Value = serde_json::from_str(&body).unwrap();
        let versa = row(&status, "chat/versa_azure");
        assert_eq!(versa["reduced"], json!(reduced), "{caller:?}: {versa}");
        if reduced {
            assert!(versa.get("destination").is_none(), "{versa}");
            assert!(versa.get("model").is_none(), "{versa}");
            assert_eq!(
                versa["left_out_of_check_all"],
                json!(biorouter::model_setup::PRIVATE_NEEDS_STANDING)
            );
        } else {
            assert!(versa.get("destination").is_some(), "{versa}");
        }
        // A public row is whole for everyone.
        assert_eq!(row(&status, "chat/openai")["reduced"], json!(false));
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn starting_a_check_needs_the_proof() {
    let app = daemon().await;
    seed_providers().await;
    for caller in [Caller::SecretOnly, Caller::StatedPrivate] {
        let (status, body) = call(
            &app,
            "POST",
            "/models/checks",
            caller,
            json!({"targets": ["chat/openai"]}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{caller:?}: {body}");
        assert_eq!(
            body,
            biorouter_server::routes::models::CHECK_NEEDS_THE_PERSON
        );
    }
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        Caller::Proof,
        json!({"targets": ["no-such-kind/x/y"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_proven_check_returns_a_job_and_its_results_arrive() {
    let app = daemon().await;
    seed_providers().await;
    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        Caller::Proof,
        json!({"targets": ["chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let started: Value = serde_json::from_str(&body).unwrap();
    let id = started["job"]["id"].as_str().expect("a job id").to_string();

    let view = wait_done(&app, &id, Caller::Proof).await;
    let text = view.to_string();
    assert!(
        !text.contains(SEEDED_KEY),
        "a key's value reached the job: {text}"
    );
    assert!(
        !text.contains("bad key"),
        "the provider's own words reached the job: {text}"
    );
    let result = &view["targets"][0]["result"];
    assert_eq!(result["outcome"], json!("failed"), "{view}");
    let credentials = result["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["name"] == "Credentials")
        .expect("a Credentials step");
    assert_eq!(credentials["class"], json!("auth"), "{credentials}");
    assert_eq!(
        result["fix"],
        json!("OpenAI did not accept the key. Enter it again with Set up… (Models > Chat models).")
    );

    // The row shows the kept result.
    let (_, body) = call(&app, "GET", "/models/status", Caller::Proof, Value::Null).await;
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        row(&status, "chat/openai")["state"],
        json!("needs_attention")
    );
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_page_job_is_listed_only_with_the_proof_and_stops_through_its_own_cancel() {
    let app = daemon().await;
    // A loopback provider that never answers, so the job is still running when
    // it is listed and stopped.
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

    let (status, body) = call(
        &app,
        "POST",
        "/models/checks",
        Caller::Proof,
        json!({"targets": ["chat/openai"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let started: Value = serde_json::from_str(&body).unwrap();
    let id = started["job"]["id"].as_str().unwrap().to_string();

    let listed = |body: &str| -> bool {
        let list: Value = serde_json::from_str(body).unwrap();
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "model_check")
    };
    let (_, body) = call(&app, "GET", "/active_work", Caller::SecretOnly, Value::Null).await;
    assert!(
        !listed(&body),
        "a secret-only caller saw a page job: {body}"
    );
    let (_, body) = call(&app, "GET", "/active_work", Caller::Proof, Value::Null).await;
    assert!(
        listed(&body),
        "the proven desktop did not see its job: {body}"
    );

    // Stopping needs the proof too.
    let (status, _) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        Caller::SecretOnly,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &app,
        "POST",
        &format!("/models/checks/{id}/cancel"),
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let view = wait_done(&app, &id, Caller::Proof).await;
    assert_eq!(view["stopped"], json!(true), "{view}");
    assert_eq!(view["targets"][0]["phase"], json!("stopped"), "{view}");
    let (_, body) = call(&app, "GET", "/active_work", Caller::Proof, Value::Null).await;
    assert!(!listed(&body), "a stopped job is still listed: {body}");

    let (status, _) = call(
        &app,
        "GET",
        "/models/checks/job-0",
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
