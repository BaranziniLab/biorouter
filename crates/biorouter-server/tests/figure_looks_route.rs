//! The looks a person picks under a figure, `POST /sessions/{id}/figures/{figure}/look`: who may pick one, on a
//! daemon with a key, one that never had one (SD-25), and one whose key did not arrive.
//!
//! Both proofs are process-wide `OnceLock`s, so each test runs in a process of its own.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::Router;
use biorouter::privacy::ProviderTier;
use biorouter::session::SessionType;
use biorouter_server::auth;
use biorouter_server::routes::figures::{routes, LOOK_NEEDS_USER, NOT_A_FIGURE, NOT_A_LOOK};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const SECRET: &str = "fixture-daemon-secret";
const COOKIE: &str = "fixture-browser-token";
const PROOF: &str = "fixture-desktop-proof";

struct Daemon {
    state: Arc<AppState>,
    app: Router,
    chat: String,
}

impl Daemon {
    /// `key`: the daemon holds the desktop's. `promised`: its launcher said that it would.
    async fn start(key: bool, promised: bool) -> Self {
        auth::install_user_action_digest(
            key.then(|| <sha2::Sha256 as sha2::Digest>::digest(PROOF.as_bytes()).into()),
        );
        auth::install_served_operator(COOKIE.into(), ProviderTier::Public);
        biorouter_server::launch::record_launch_state(promised);
        let state = AppState::new().await.unwrap();
        let app = routes(Arc::clone(&state))
            .layer(from_fn_with_state(SECRET.to_owned(), auth::check_token));
        let sessions = state.session_manager();
        let chat = sessions
            .create_session(std::env::temp_dir(), "Figures".into(), SessionType::User)
            .await
            .unwrap();
        Self {
            chat: chat.id,
            state,
            app,
        }
    }

    async fn pick(&self, who: Who, figure: &str, body: Value) -> (StatusCode, String) {
        let mut request = Request::post(format!("/sessions/{}/figures/{figure}/look", self.chat))
            .header("x-secret-key", SECRET);
        match who {
            Who::SecretOnly => {}
            Who::Desktop => request = request.header("x-user-action", PROOF),
            Who::Page => {
                request = request
                    .header("cookie", format!("biorouter_session={COOKIE}"))
                    .header("sec-fetch-site", "same-origin")
                    .header("sec-fetch-mode", "cors")
                    .header("sec-fetch-dest", "empty");
            }
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 8192).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn kept(&self) -> Option<Value> {
        let sessions = self.state.session_manager();
        sessions
            .get_extension_state(&self.chat, "figure_looks", "v1")
            .await
            .unwrap()
    }
}

#[derive(Clone, Copy)]
enum Who {
    SecretOnly,
    Desktop,
    Page,
}

#[tokio::test]
async fn the_person_at_the_desktop_picks_a_look_and_the_chat_stays_where_it_is() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let daemon = Daemon::start(true, true).await;
    let sessions = daemon.state.session_manager();
    let before = sessions.get_session(&daemon.chat, false).await.unwrap();
    // `updated_at` counts whole seconds.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    let both = json!({"quick": ["other", "larger", "other"]});
    for who in [Who::SecretOnly, Who::Page] {
        let refused = daemon.pick(who, "fig-7k2m9q", both.clone()).await;
        assert_eq!(refused, (StatusCode::FORBIDDEN, LOOK_NEEDS_USER.to_owned()));
    }
    assert_eq!(daemon.kept().await, None);

    let (status, body) = daemon.pick(Who::Desktop, "fig-7k2m9q", both).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, r#"{"quick":["larger","other"]}"#)
    );
    daemon
        .pick(Who::Desktop, "panel-2", json!({"quick": ["fewer"]}))
        .await;
    assert_eq!(
        daemon.kept().await,
        Some(json!({"fig-7k2m9q": ["larger", "other"], "panel-2": ["fewer"]}))
    );
    // What the page reads when the chat is opened again.
    let after = sessions.get_session(&daemon.chat, false).await.unwrap();
    assert_eq!(
        json!(after)["extension_data"]["figure_looks.v1"]["panel-2"],
        json!(["fewer"])
    );
    assert_eq!(after.updated_at, before.updated_at);

    let none = daemon
        .pick(Who::Desktop, "fig-7k2m9q", json!({"quick": []}))
        .await;
    assert_eq!(none, (StatusCode::OK, r#"{"quick":[]}"#.to_owned()));
    assert_eq!(daemon.kept().await, Some(json!({"panel-2": ["fewer"]})));

    for figure in ["Fig%201", "-a", &"a".repeat(41)] {
        let answer = daemon
            .pick(Who::Desktop, figure, json!({"quick": []}))
            .await;
        assert_eq!(answer, (StatusCode::BAD_REQUEST, NOT_A_FIGURE.to_owned()));
    }
    for body in [
        json!({}),
        json!({"quick": ["bigger"]}),
        json!({"quick": [{"text": "x9"}]}),
        json!({"quick": [], "look": {"text": "x9"}}),
    ] {
        let answer = daemon.pick(Who::Desktop, "panel-2", body).await;
        assert_eq!(answer, (StatusCode::BAD_REQUEST, NOT_A_LOOK.to_owned()));
    }
    assert_eq!(daemon.kept().await, Some(json!({"panel-2": ["fewer"]})));
}

#[tokio::test]
async fn on_a_daemon_with_no_key_the_person_in_the_page_picks() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let daemon = Daemon::start(false, false).await;
    let larger = json!({"quick": ["larger"]});
    for who in [Who::SecretOnly, Who::Desktop] {
        let (status, _) = daemon.pick(who, "fig-7k2m9q", larger.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = daemon.pick(Who::Page, "fig-7k2m9q", larger).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(daemon.kept().await, Some(json!({"fig-7k2m9q": ["larger"]})));
}

#[tokio::test]
async fn a_desktop_daemon_whose_key_did_not_arrive_lets_nobody_pick() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let daemon = Daemon::start(false, true).await;
    for who in [Who::SecretOnly, Who::Desktop, Who::Page] {
        let answer = daemon
            .pick(who, "fig-7k2m9q", json!({"quick": ["larger"]}))
            .await;
        assert_eq!(answer, (StatusCode::FORBIDDEN, LOOK_NEEDS_USER.to_owned()));
    }
    assert_eq!(daemon.kept().await, None);
}
