//! The account routes on a daemon that holds a user-action key (the desktop's):
//! `GET|POST /config/provider_profiles`, `POST /config/provider_profiles/rename`,
//! `DELETE /config/provider_profiles/{provider}/{alias}` and
//! `GET /config/setup_fields/{target}`.
//!
//! - every write (create, rename, remove) is refused without the proof, with a sentence;
//! - an account created with a name gets a slug derived from it, and the name is listed;
//! - a rename keeps the account id and slug, and a taken name is refused with the sentence
//!   the dialog shows;
//! - the main account can be named, and the name is listed;
//! - a private account's settings are withheld from a caller without private standing, here
//!   and in its setup fields, and a secret is served only as `saved`.
//!
//! ⚠ Its own binary: the user-action digest is a process-global `OnceLock`.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const SECRET: &str = "provider-profiles-routes-secret";
const USER_KEY: &str = "provider-profiles-routes-user-action-key";

#[derive(Clone, Copy, Debug)]
enum Caller {
    SecretOnly,
    Proof,
}

fn daemon() -> Router {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    biorouter_server::routes::provider_profiles::routes()
        .merge(biorouter_server::routes::setup_fields::routes())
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
    if let Caller::Proof = caller {
        builder = builder.header("X-User-Action", USER_KEY);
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

async fn listing(app: &Router, caller: Caller) -> Value {
    let (status, body) = call(app, "GET", "/config/provider_profiles", caller, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn listed<'a>(listing: &'a Value, selector: &str) -> &'a Value {
    listing["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .find(|profile| profile["selector"] == selector)
        .unwrap_or_else(|| panic!("{selector} is not listed in {listing}"))
}

#[tokio::test]
#[serial]
async fn accounts_are_named_renamed_and_removed_by_a_person_only() {
    let app = daemon();
    let create = json!({"provider": "claude_code", "name": "Routes Lab", "values": {}});

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::SecretOnly,
        create.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body.contains("Settings"),
        "the refusal is a sentence: {body}"
    );

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        create.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(created["alias"], "routes-lab");
    assert_eq!(created["name"], "Routes Lab");
    let selector = created["selector"].as_str().unwrap().to_string();
    assert_eq!(selector, "claude_code@routes-lab");
    assert_eq!(
        listed(&listing(&app, Caller::SecretOnly).await, &selector)["name"],
        "Routes Lab"
    );

    // The same name again, in another case, is refused with the dialog's sentence.
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({"provider": "claude_code", "name": "routes LAB", "values": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        "You already have a Claude Code account named routes LAB."
    );

    let rename = json!({"target": selector, "name": "Routes Wet Lab"});
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::SecretOnly,
        rename.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        rename,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let after = listing(&app, Caller::SecretOnly).await;
    let renamed = listed(&after, &selector);
    assert_eq!(renamed["name"], "Routes Wet Lab");
    assert_eq!(renamed["alias"], "routes-lab", "a rename keeps the slug");

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": selector, "name": "bad (name)"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The main account can be named, held to the same rule.
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": "claude_code", "name": "routes wet lab"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": "claude_code", "name": "Routes Home"}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        listing(&app, Caller::SecretOnly).await["main_names"]["claude_code"],
        "Routes Home"
    );

    let path = "/config/provider_profiles/claude_code/routes-lab";
    let (status, body) = call(&app, "DELETE", path, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(&app, "DELETE", path, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let gone = listing(&app, Caller::SecretOnly).await;
    assert!(!gone["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|profile| profile["selector"] == selector));
}

#[tokio::test]
#[serial]
async fn a_private_accounts_settings_need_private_standing() {
    let app = daemon();
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({
            "provider": "versa_azure",
            "name": "Routes Private",
            "values": {
                "VERSA_AZURE_API_KEY": "routes-throwaway-key",
                "VERSA_AZURE_ENDPOINT": "https://lab.example.test/general"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("routes-throwaway-key"), "{body}");
    let selector = "versa_azure@routes-private";

    let reduced = listing(&app, Caller::SecretOnly).await;
    let row = listed(&reduced, selector);
    assert_eq!(row["reduced"], true);
    assert_eq!(row["settings"], json!({}));
    assert_eq!(
        row["name"], "Routes Private",
        "a name is the person's label and stays"
    );

    let whole = listing(&app, Caller::Proof).await;
    let row = listed(&whole, selector);
    assert_eq!(row["reduced"], false);
    assert_eq!(
        row["settings"]["VERSA_AZURE_ENDPOINT"],
        "https://lab.example.test/general"
    );

    let fields_uri = format!("/config/setup_fields/{selector}");
    let (status, body) = call(&app, "GET", &fields_uri, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("lab.example.test"), "{body}");
    assert!(!body.contains("routes-throwaway-key"), "{body}");
    let fields: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(fields["reduced"], true);

    let (status, body) = call(&app, "GET", &fields_uri, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.contains("routes-throwaway-key"),
        "a secret is never served: {body}"
    );
    let fields: Value = serde_json::from_str(&body).unwrap();
    let field = |key: &str| {
        fields["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["field"]["key"] == key)
            .unwrap_or_else(|| panic!("no {key} in {fields}"))
            .clone()
    };
    assert_eq!(field("VERSA_AZURE_API_KEY")["saved"], true);
    assert_eq!(
        field("VERSA_AZURE_ENDPOINT")["value"],
        "https://lab.example.test/general"
    );

    let (status, body) = call(
        &app,
        "DELETE",
        "/config/provider_profiles/versa_azure/routes-private",
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// `POST /config/check_provider` with a candidate for an account, new or saved, builds the
/// provider in the account's sealed candidate scope: the typed key goes only to the address the
/// form shows, and the first account's host is never asked. Two loopback hosts stand in for the
/// first account's endpoint and the new account's, and each records what reached it.
#[tokio::test]
#[serial]
async fn an_account_candidate_never_reaches_the_first_accounts_host() {
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let first = MockServer::start().await;
    let second = MockServer::start().await;
    for server in [&first, &second] {
        Mock::given(any())
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": {"message": "invalid api key"}})),
            )
            .mount(server)
            .await;
    }
    let config = biorouter::config::Config::global();
    config.set_param("OPENAI_HOST", first.uri()).unwrap();
    config
        .set_secret("OPENAI_API_KEY", &"routes-first-account-key".to_string())
        .unwrap();

    // `daemon` installs the digest the check reads, and serves the account routes.
    let accounts = daemon();
    let state = biorouter_server::state::AppState::new().await.unwrap();
    let app = biorouter_server::routes::config_management::routes(state);
    let check = |body: Value| {
        let app = app.clone();
        async move { call(&app, "POST", "/config/check_provider", Caller::Proof, body).await }
    };

    // A new account: the typed key goes to the typed host only.
    let (status, body) = check(json!({
        "provider": "openai",
        "account": "new",
        "live": true,
        "candidate": {
            "OPENAI_API_KEY": "routes-second-account-key",
            "OPENAI_HOST": second.uri(),
        }
    }))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let asked = second.received_requests().await.unwrap();
    assert!(!asked.is_empty(), "the new account's host was asked");
    for request in &asked {
        let bearer = request
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert_eq!(bearer, "Bearer routes-second-account-key");
    }
    assert!(
        first.received_requests().await.unwrap().is_empty(),
        "the first account's host is never asked for a new account's check"
    );

    // A saved account checked with a newly typed key: its own host, never the first account's.
    let (status, body) = call(
        &accounts,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({
            "provider": "openai",
            "name": "Routes Work",
            "values": {"OPENAI_API_KEY": "routes-saved-key", "OPENAI_HOST": second.uri()}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(created["selector"], "openai@routes-work");
    second.reset().await;
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"error": {"message": "invalid api key"}})),
        )
        .mount(&second)
        .await;
    let (status, body) = check(json!({
        "provider": "openai@routes-work",
        "live": true,
        "candidate": {"OPENAI_API_KEY": "routes-typed-key"}
    }))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let asked = second.received_requests().await.unwrap();
    assert!(!asked.is_empty(), "the saved account's own host was asked");
    for request in &asked {
        assert_eq!(
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer routes-typed-key")
        );
    }
    assert!(
        first.received_requests().await.unwrap().is_empty(),
        "the first account's host is never asked for a saved account's check"
    );

    biorouter::providers::provider_profiles::delete_profile("openai@routes-work").unwrap();
    let _ = config.delete("OPENAI_HOST");
    let _ = config.delete_secret("OPENAI_API_KEY");
}
