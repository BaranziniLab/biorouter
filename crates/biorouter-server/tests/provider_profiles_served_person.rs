//! The account routes on a `biorouter serve` daemon (SD-18): the person in the
//! served page adds, names, renames, signs out and removes an account, and a
//! caller holding only the daemon secret cannot.
//!
//! - create, rename, sign-out and remove admit a request carrying the served
//!   document's cookie and a same-origin script's Fetch Metadata;
//! - each is refused, with a sentence, to the secret alone and to the cookie
//!   without the browser's metadata;
//! - the served person is not the desktop's person for an account's address
//!   (`user_action_proof` stays unproven), so a sign-out answer never carries
//!   the account's folder or whole address.
//!
//! No vendor CLI runs: the account's folder is new, so it has nothing to sign
//! out and reads signed out (or not installed) without a spawn.
//!
//! ⚠ Its own binary: the served operator and the user-action digest are
//! process-global `OnceLock`s, and nothing here installs a digest, which is how
//! `biorouter serve` starts its daemon.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use biorouter::privacy::ProviderTier;
use biorouter_server::auth::{install_served_operator, user_action_proof, UserActionProof};
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const BROWSER_TOKEN: &str = "7b1e3d5f9a2c4e6a8b0d1f3a5c7e9b2d";

/// A request shaped like one the served page's own script sends.
const SERVED_PAGE: &[(&str, &str)] = &[
    (
        "cookie",
        "biorouter_session=7b1e3d5f9a2c4e6a8b0d1f3a5c7e9b2d",
    ),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
];

/// The cookie without a browser's Fetch Metadata: what `curl` sends after
/// reading the token.
const COOKIE_ONLY: &[(&str, &str)] = &[(
    "cookie",
    "biorouter_session=7b1e3d5f9a2c4e6a8b0d1f3a5c7e9b2d",
)];

const SECRET_ONLY: &[(&str, &str)] = &[];

fn serve_daemon() -> Router {
    install_served_operator(BROWSER_TOKEN.to_string(), ProviderTier::Public);
    biorouter_server::auth::adopt_served_operator_capability(ProviderTier::Public);
    biorouter_server::launch::record_launch_state(false);
    assert_eq!(
        user_action_proof(&HeaderMap::new()),
        UserActionProof::NoKeyInstalled,
        "something in this binary installed a user-action digest, so these tests would be \
         measuring a desktop daemon rather than a `biorouter serve` one"
    );
    biorouter_server::routes::provider_profiles::routes()
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    pairs: &[(&str, &str)],
    body: Value,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in pairs {
        builder = builder.header(*name, *value);
    }
    let request = if body.is_null() {
        builder.body(Body::empty()).unwrap()
    } else {
        builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let response = app.clone().oneshot(request).await.unwrap();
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

/// Each write refused to `pairs`, with the route's sentence.
async fn refused(app: &Router, pairs: &[(&str, &str)], what: &str, selector: &str) {
    let (provider, alias) = selector.split_once('@').unwrap();
    for (method, uri, body) in [
        (
            "POST",
            "/config/provider_profiles".to_string(),
            json!({"provider": "claude_code", "name": "Served Other", "values": {}}),
        ),
        (
            "POST",
            "/config/provider_profiles/rename".to_string(),
            json!({"target": selector, "name": "Served Renamed"}),
        ),
        (
            "POST",
            format!("/config/provider_profiles/{provider}/{alias}/sign_out"),
            Value::Null,
        ),
        (
            "DELETE",
            format!("/config/provider_profiles/{provider}/{alias}"),
            Value::Null,
        ),
    ] {
        let (status, body) = send(app, method, &uri, pairs, body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{what} reached {method} {uri}: {body}"
        );
        assert!(
            body.contains("Settings"),
            "the refusal is a sentence: {body}"
        );
    }
}

#[tokio::test]
#[serial]
async fn the_served_person_adds_names_signs_out_and_removes_an_account() {
    let app = serve_daemon();

    let (status, body) = send(
        &app,
        "POST",
        "/config/provider_profiles",
        SERVED_PAGE,
        json!({"provider": "claude_code", "name": "Served Lab", "values": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    let selector = created["selector"].as_str().unwrap().to_string();
    assert_eq!(selector, "claude_code@served-lab");
    assert_eq!(created["name"], "Served Lab");

    refused(&app, SECRET_ONLY, "the secret alone", &selector).await;
    refused(
        &app,
        COOKIE_ONLY,
        "the cookie without browser metadata",
        &selector,
    )
    .await;

    let (status, body) = send(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        SERVED_PAGE,
        json!({"target": selector, "name": "Served Wet Lab"}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = send(
        &app,
        "GET",
        "/config/provider_profiles",
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listing: Value = serde_json::from_str(&body).unwrap();
    let row = listing["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["selector"] == selector.as_str())
        .unwrap_or_else(|| panic!("{selector} is not listed: {listing}"));
    assert_eq!(row["name"], "Served Wet Lab");
    assert_eq!(row["chats"], 0, "a new account has no chats on it: {row}");

    let (status, body) = send(
        &app,
        "POST",
        "/config/provider_profiles/claude_code/served-lab/sign_out",
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answer["account"], selector.as_str(), "{answer}");
    assert!(
        matches!(
            answer["state"].as_str(),
            Some("not_signed_in" | "not_installed")
        ),
        "a folder nobody signed in to reads signed out: {answer}"
    );
    assert!(
        answer["folder"].is_null() && answer["address"].is_null(),
        "the served person is not the desktop's person for an account's folder: {answer}"
    );

    let (status, body) = send(
        &app,
        "DELETE",
        "/config/provider_profiles/claude_code/served-lab",
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = send(
        &app,
        "GET",
        "/config/provider_profiles",
        SERVED_PAGE,
        Value::Null,
    )
    .await;
    assert!(!body.contains(&selector), "the account is gone: {body}");
}
