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
