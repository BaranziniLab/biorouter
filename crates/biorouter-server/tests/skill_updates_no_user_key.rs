//! SD-21: on a `biorouter serve` daemon, which holds no proof-of-user key
//! (SD-7), the person in the served page acts on skill updates (apply over an
//! edited copy, stop, resume, keep, restore, deleting saved copies, and
//! claiming a notice), and a caller holding only the daemon secret still
//! cannot.
//!
//! The person routes ask what package removal asks
//! (`routes::shell::package_removal_allowed`): the served document's cookie
//! with a same-origin page script's Fetch Metadata (SD-18's proof) on a keyless
//! daemon whose launcher promised no key, and never a request that states its
//! provider in `X-Caller-Provider`, which is how an agent's own requests read.
//! The reads (`GET /skills/updates`, its history and its notices) need only
//! the secret.
//!
//! What "admitted" means below: a person's request for a skill this daemon
//! does not track gets the route's own `404`, which the gate's `403` would have
//! hidden. Nothing here reaches the network; a check (`POST
//! /skills/updates/check`) reads BAAM's listing, so it is pinned by the engine
//! and schedule tests instead.
//!
//! ⚠ **Its own test binary on purpose**: the user-action digest and the served
//! operator are process-global `OnceLock`s. Nothing here installs a digest,
//! which is exactly how `biorouter serve` starts its daemon.

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root
// before `main`, so nothing here can read or write the developer's real skills.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use biorouter::privacy::ProviderTier;
use biorouter_server::auth::{install_served_operator, user_action_proof, UserActionProof};
use biorouter_server::routes::skills::SKILL_UPDATE_PERSON_REFUSAL;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

/// The server secret this binary's "daemon" was launched with.
const TEST_SECRET: &str = "sd21-skill-updates-no-user-key";

/// The browser token `biorouter serve` would have minted for this launch.
const BROWSER_TOKEN: &str = "7c1e9a3d5b2f4e6a8c0b1d3f5a7e9c2b";

/// A request shaped like one the served page's own script sends.
const SERVED_PAGE: &[(&str, &str)] = &[
    (
        "cookie",
        "biorouter_session=7c1e9a3d5b2f4e6a8c0b1d3f5a7e9c2b",
    ),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
];

/// The served page's headers plus the provider an agent names on its own
/// requests: refused on every daemon.
const SERVED_PAGE_NAMING_A_PROVIDER: &[(&str, &str)] = &[
    (
        "cookie",
        "biorouter_session=7c1e9a3d5b2f4e6a8c0b1d3f5a7e9c2b",
    ),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
    ("x-caller-provider", "versa_azure"),
];

/// The cookie alone: what `curl` sends after reading the token, without a
/// browser's Fetch Metadata.
const COOKIE_ONLY: &[(&str, &str)] = &[(
    "cookie",
    "biorouter_session=7c1e9a3d5b2f4e6a8c0b1d3f5a7e9c2b",
)];

/// A cross-site request carrying the cookie.
const CROSS_SITE: &[(&str, &str)] = &[
    (
        "cookie",
        "biorouter_session=7c1e9a3d5b2f4e6a8c0b1d3f5a7e9c2b",
    ),
    ("sec-fetch-site", "cross-site"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
];

/// A wrong token in the cookie, with otherwise perfect browser headers.
const WRONG_COOKIE: &[(&str, &str)] = &[
    ("cookie", "biorouter_session=not-the-token"),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-mode", "cors"),
    ("sec-fetch-dest", "empty"),
];

/// Every test here stands on this: the daemon under test holds no key, and it
/// is serving a page whose token is [`BROWSER_TOKEN`].
fn a_keyless_serve_daemon() {
    assert_eq!(
        user_action_proof(&HeaderMap::new()),
        UserActionProof::NoKeyInstalled,
        "something in this binary installed a user-action digest, so these tests would be \
         measuring a desktop daemon rather than a `biorouter serve` one"
    );
    install_served_operator(BROWSER_TOKEN.to_string(), ProviderTier::Public);
}

/// One request through the same `check_token` middleware the real daemon
/// installs, with the secret and `extra` headers.
async fn send(
    state: Arc<AppState>,
    method: &str,
    uri: &str,
    extra: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let app = biorouter_server::routes::skills::routes(state).layer(
        axum::middleware::from_fn_with_state(
            TEST_SECRET.to_string(),
            biorouter_server::auth::check_token,
        ),
    );
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", TEST_SECRET);
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let request = match body {
        Some(json) => builder
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&json).unwrap())),
        None => builder.body(Body::empty()),
    }
    .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into())),
    )
}

/// The person routes, each with a body naming a skill this daemon does
/// not track, so an admitted request gets the route's own answer.
fn person_routes() -> Vec<(&'static str, Value, StatusCode)> {
    vec![
        (
            "/skills/updates/check-selected",
            json!({ "ids": ["not-a-tracked-skill"] }),
            StatusCode::NOT_FOUND,
        ),
        (
            "/skills/updates/check-selected",
            json!({ "ids": [] }),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/skills/updates/apply",
            json!({ "ids": ["not-a-tracked-skill"] }),
            StatusCode::NOT_FOUND,
        ),
        (
            "/skills/updates/settings",
            json!({ "id": "not-a-tracked-skill", "updates": "off", "keep": true }),
            StatusCode::NOT_FOUND,
        ),
        (
            "/skills/updates/restore",
            json!({ "id": "not-a-tracked-skill" }),
            StatusCode::NOT_FOUND,
        ),
        (
            "/skills/updates/backups/delete",
            json!({ "id": "not-a-tracked-skill" }),
            StatusCode::NOT_FOUND,
        ),
        (
            "/skills/updates/notices/claim",
            json!({ "surface": "served" }),
            StatusCode::OK,
        ),
    ]
}

/// ⚠ **Fails with the gate removed**: every route answers its own status to
/// the secret alone.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_caller_with_only_the_secret_cannot_change_a_persons_skills() {
    a_keyless_serve_daemon();
    let state = AppState::new().await.unwrap();
    for (headers_named, headers) in [
        ("the secret alone", &[][..]),
        ("the cookie without browser metadata", COOKIE_ONLY),
        ("a cross-site request", CROSS_SITE),
        ("a wrong cookie", WRONG_COOKIE),
        (
            "the served page naming a provider",
            SERVED_PAGE_NAMING_A_PROVIDER,
        ),
    ] {
        for (uri, body, _) in person_routes() {
            let (status, answer) = send(state.clone(), "POST", uri, headers, Some(body)).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{uri} with {headers_named}: {answer}"
            );
            assert_eq!(
                answer,
                Value::String(SKILL_UPDATE_PERSON_REFUSAL.to_string()),
                "{uri} with {headers_named} is refused in words a person can act on"
            );
        }
    }
}

/// The negative control for the test above: the same requests, from the
/// served page, pass the gate and get each route's own answer.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_person_in_the_served_page_is_admitted() {
    a_keyless_serve_daemon();
    let state = AppState::new().await.unwrap();
    for (uri, body, expected) in person_routes() {
        let (status, answer) = send(state.clone(), "POST", uri, SERVED_PAGE, Some(body)).await;
        assert_eq!(status, expected, "{uri} from the served page: {answer}");
        if expected == StatusCode::NOT_FOUND {
            let text = answer.as_str().unwrap_or_default();
            assert!(
                text.contains("does not track") && text.contains("not-a-tracked-skill"),
                "{uri} names what it does not track: {answer}"
            );
        }
    }
    // The terminal claims its own notices; this route claims for a page.
    let (status, answer) = send(
        state.clone(),
        "POST",
        "/skills/updates/notices/claim",
        SERVED_PAGE,
        Some(json!({ "surface": "terminal" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
}

/// The reads need only the secret: a model may say where a skill stands, and
/// reading a notice does not mark it shown.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_reads_need_only_the_secret() {
    a_keyless_serve_daemon();
    let state = AppState::new().await.unwrap();
    let (status, overview) = send(state.clone(), "GET", "/skills/updates", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(overview["items"], json!([]), "{overview}");
    assert_eq!(overview["needsYou"], json!(0), "{overview}");

    let (status, history) = send(state.clone(), "GET", "/skills/updates/history", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(history, json!([]));

    let (status, notices) = send(
        state.clone(),
        "GET",
        "/skills/updates/notices?surface=served",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{notices}");
    assert_eq!(notices, json!([]));

    // Without the secret, nothing: the reads sit behind `check_token` like
    // every other route.
    let app = biorouter_server::routes::skills::routes(state).layer(
        axum::middleware::from_fn_with_state(
            TEST_SECRET.to_string(),
            biorouter_server::auth::check_token,
        ),
    );
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/skills/updates")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
