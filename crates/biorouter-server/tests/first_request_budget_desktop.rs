//! First-request budget, desktop rosters: the first request a chat opened from the desktop app sends
//! to its model, with Biorouter Copilot offered (`desktop`) and with Copilot installed but not yet
//! allowed by the person (`desktop-copilot-not-allowed`, the first chat on a Mac before Copilot's
//! Accessibility and Screen Recording grants, where Copilot keeps one sentence and offers no tool).
//!
//! Its own binary, because the settings, Crew and models hosts are process-global `OnceLock`s. It
//! sets up the daemon the way `commands/agent.rs` does for a desktop launch (the person's key, the
//! three hosts, the privacy records, `BIOROUTER_DESKTOP_BROWSER=1`), and for each roster opens a
//! chat through `/agent/start`, posts a fresh window snapshot, and sends one `/reply` to a fake
//! model on loopback. Copilot's answer is pinned for each chat, so both rosters are measured on
//! every OS. The counts are compared with
//! `crates/biorouter/tests/budget/first-request-ceilings.json` (see `budget_support`).
//!
//! In process, so this binary clears its own environment before `main` (`isolate_this_process`):
//! a provider key or a `BIOROUTER_*` variable in the developer's shell must not change the roster.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[path = "../../biorouter/tests/budget_support/mod.rs"]
mod budget_support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::config::paths::Paths;
use biorouter::conversation::message::Message;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

use budget_support::{FakeModel, FirstRequest, Scrub, FIRST_MESSAGE};

const SECRET: &str = "first-request-budget-secret";
const USER_KEY: &str = "first-request-budget-user-action-key";

/// The scratch folder this binary's environment points into, made before `main`.
static SCRATCH: OnceLock<PathBuf> = OnceLock::new();

/// Leaves `BIOROUTER_PATH_ROOT` to `test_sandbox`'s constructor, which sets it and freezes every
/// cell there. The two constructors run in link order, which changes from build to build: when
/// this one set its own root first, the sandbox froze the cells at that root and its four checks
/// failed ("outside the sandbox"). `isolate_this_process` keeps the variable and `TMPDIR`, so the
/// sandbox root is the same whichever runs first.
#[ctor::ctor]
fn isolate() {
    let scratch = tempfile::tempdir().expect("a scratch folder").keep();
    let home = scratch.join("home");
    std::fs::create_dir_all(&home).expect("a scratch home");
    budget_support::isolate_this_process(&home);
    // Read once (`desktop_browser_available`), so set before anything can read it.
    std::env::set_var("BIOROUTER_DESKTOP_BROWSER", "1");
    let _ = SCRATCH.set(scratch);
}

/// What `commands/agent.rs` `run` and `install_user_action_proof` do before serving a desktop
/// launch: the launcher sent the person's key, and no Copilot or folder passphrase.
async fn desktop_daemon() -> Arc<AppState> {
    biorouter::session::SessionManager::instance()
        .validate_storage()
        .unwrap();
    biorouter::privacy::load_privacy_tiers_from_config();
    biorouter::privacy::load_mixing_policy_from_record();
    biorouter::model_setup::observe_config_writes();
    biorouter::config::retired_lead_worker::migrate_on_start();
    biorouter::extension_rename::migrate_on_start();

    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_computer_use_action_digest(None);
    biorouter_server::auth::install_folder_access_action_digest(None);
    biorouter_server::launch::record_launch_state_with(
        biorouter_server::launch::launcher_declared_a_user_action_key_in_env(),
        biorouter_server::launch::operator_allowed_public_decision_models_in_env(),
    );
    biorouter::security::computer_use::set_consent_available(
        biorouter_server::auth::computer_use_approval_possible(true),
    );
    biorouter::pending_user_action::set_user_proof_available(true);
    biorouter_server::auth::install_user_action_digest(Some(digest));

    let state = AppState::new().await.unwrap();
    biorouter_server::workspace::services::install_workspace_services(state.clone());
    biorouter_server::routes::crew_tools::install(state.clone());
    biorouter_server::routes::models_tools::install(state.clone());
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    biorouter_server::workspace::services::restore_job_watches(state.clone()).await;
    state
}

/// Pin Biorouter Copilot's answer for the next chat, whatever this machine's runtime and grants.
fn copilot(support: biorouter_mcp::Support) {
    biorouter_mcp::computer_use::support::test_support::pin(Some(support));
}

/// Open a chat the way the desktop app does, post a fresh window snapshot and send the first
/// message; the chat's first turn as the fake model received it.
async fn first_turn_of_a_new_chat(app: &axum::Router, work: &Path, model: &FakeModel) -> Value {
    let before = model.turns().len();
    let (status, body) = send(
        app,
        "POST",
        "/agent/start",
        json!({ "working_dir": work.to_string_lossy() }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "/agent/start: {body}");
    let session_id = serde_json::from_str::<Value>(&body).unwrap()["id"]
        .as_str()
        .expect("/agent/start names the chat")
        .to_string();

    let (status, body) = send(
        app,
        "PUT",
        "/settings/client-state",
        json!({
            "clientId": "first-request-budget-window",
            "surface": "desktop",
            "snapshot": {"appearance.theme": "light"},
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "/settings/client-state: {body}"
    );

    let (status, body) = send(
        app,
        "POST",
        "/reply",
        json!({
            "user_message": Message::user().with_text(FIRST_MESSAGE),
            "session_id": session_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "/reply: {body}");
    model.turns().get(before).cloned().unwrap_or_else(|| {
        panic!("the chat's first turn never reached the fake model; the reply stream was:\n{body}")
    })
}

async fn send(app: &axum::Router, method: &str, uri: &str, body: Value) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("X-Secret-Key", SECRET)
        .header("X-User-Action", USER_KEY)
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = tokio::time::timeout(
        Duration::from_secs(180),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .unwrap_or_else(|_| panic!("{method} {uri} did not finish within three minutes"))
    .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_request_of_a_desktop_chat_fits_its_ceilings() {
    let scratch = SCRATCH.get().expect("the scratch folder made before main");
    let root = PathBuf::from(Paths::path_root_override().expect("a scratch root"));
    assert!(
        !Paths::config_dir().join("config.yaml").exists(),
        "the budget needs a fresh root, and {} already holds a config.yaml",
        root.display()
    );
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let model = FakeModel::start().await;
    // The desktop app's configured model, as `biorouter configure` or onboarding leaves it, and
    // the launcher's declaration that it sends the person's key.
    std::env::set_var("BIOROUTER_PROVIDER", "openai");
    std::env::set_var("BIOROUTER_MODEL", "gpt-4o");
    std::env::set_var("OPENAI_HOST", &model.endpoint);
    std::env::set_var("OPENAI_BASE_PATH", "v1/chat/completions");
    std::env::set_var("OPENAI_API_KEY", "synthetic-loopback-budget-key");
    std::env::set_var(biorouter_server::launch::USER_ACTION_EXPECTED_ENV, "1");

    let state = desktop_daemon().await;
    let app = biorouter_server::routes::configure(state.clone(), SECRET.to_string()).layer(
        axum::middleware::from_fn_with_state(
            SECRET.to_string(),
            biorouter_server::auth::check_token,
        ),
    );

    copilot(biorouter_mcp::Support::Supported);
    let offered = first_turn_of_a_new_chat(&app, &work, &model).await;
    copilot(biorouter_mcp::Support::NotAllowedYet(
        biorouter_mcp::computer_use::support::NOT_ALLOWED_YET,
    ));
    let not_allowed = first_turn_of_a_new_chat(&app, &work, &model).await;
    model.stop().await;

    let scrub = Scrub::new().path(scratch, "<root>").path(&root, "<root>");
    let request = |turn: &Value| scrub.request(&FirstRequest::from_chat_completions(turn).unwrap());
    budget_support::check_each(&[
        ("desktop", request(&offered)),
        ("desktop-copilot-not-allowed", request(&not_allowed)),
    ])
    .await;
}
