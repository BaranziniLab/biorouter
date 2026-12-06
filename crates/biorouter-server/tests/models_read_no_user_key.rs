//! `models__read` on a keyless `biorouter serve` daemon follows the calling chat's own admitted
//! capability, never SD-10's operator standing (Models design, "Private providers in a public
//! chat"): a public chat reads private rows reduced even when the served operator's model is
//! Private, and a private chat reads them whole. `models__change` opens no card there, because no
//! person's proof can be obtained.
//!
//! ⚠ **Its own test binary on purpose**: the user-action digest and the served operator are
//! process-global `OnceLock`s. Nothing here installs a digest, which is exactly how
//! `biorouter serve` starts its daemon.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use biorouter::model_setup::tool_host::{self, ModelsTool, ModelsToolCall};
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::affiliation::ModelAffiliation;
use biorouter::privacy::{CallCapability, ProviderTier};
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage};
use biorouter::session::session_manager::{SessionManager, SessionType};
use biorouter_server::auth::{install_served_operator, user_action_proof, UserActionProof};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

const BROWSER_TOKEN: &str = "5d7f9b1c3e5a7c9e1b3d5f7a9c1e3b5d";

/// A model on this machine: Private, and compatible with every institution.
struct PrivateModel;

#[async_trait::async_trait]
impl Provider for PrivateModel {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "models-read-keyless-fixture"
    }

    fn get_model_config(&self) -> biorouter::model::ModelConfig {
        biorouter::model::ModelConfig::new_or_fail("synthetic")
    }

    fn tier(&self) -> ProviderTier {
        ProviderTier::Private
    }

    fn affiliation(&self) -> Option<ModelAffiliation> {
        Some(ModelAffiliation::Local)
    }

    async fn complete_with_model(
        &self,
        _: &biorouter::model::ModelConfig,
        _: &str,
        _: &[biorouter::conversation::message::Message],
        _: &[rmcp::model::Tool],
    ) -> Result<
        (biorouter::conversation::message::Message, ProviderUsage),
        biorouter::providers::errors::ProviderError,
    > {
        unreachable!("the capability fixture is never asked")
    }
}

async fn private_capability() -> CallCapability {
    let provider: biorouter::agents::types::SharedProvider =
        Arc::new(tokio::sync::Mutex::new(Some(Arc::new(PrivateModel))));
    let capability = CallCapability::sample(&provider).await;
    assert_eq!(capability.tier(), ProviderTier::Private);
    capability
}

async fn call(
    session: &str,
    tool: ModelsTool,
    action: &str,
    params: Value,
    capability: CallCapability,
) -> Result<Value, String> {
    let host = tool_host::get().expect("the host is installed");
    host.call(ModelsToolCall {
        tool,
        action: action.to_owned(),
        params,
        session_id: session.to_owned(),
        tool_call_id: Some(format!("call-{}", uuid::Uuid::new_v4())),
        capability,
        cancel: CancellationToken::new(),
        approvals: Arc::clone(PendingUserActions::global()),
        sessions: Arc::new(SessionManager::instance()),
        progress: None,
    })
    .await
    .map_err(|error| error.to_string())
}

/// The private rows of a `status` answer.
fn private_rows(status: &Value) -> Vec<Value> {
    status["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["tier"] == "private")
        .cloned()
        .collect()
}

#[test]
fn models_read_on_a_keyless_daemon_follows_the_chats_tier() {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(async {
            // The page's operator is on a private model, as SD-10 records it.
            install_served_operator(BROWSER_TOKEN.to_string(), ProviderTier::Private);
            biorouter_server::auth::adopt_served_operator_capability(ProviderTier::Private);
            assert_eq!(
                user_action_proof(&axum::http::HeaderMap::new()),
                UserActionProof::NoKeyInstalled,
                "something in this binary installed a user-action digest"
            );
            // What `biorouterd agent` records at start for a daemon with no digest.
            biorouter::pending_user_action::set_user_proof_available(false);
            let state: Arc<AppState> = AppState::new().await.expect("app state");
            biorouter_server::routes::models_tools::install(state.clone());
            let session = state
                .session_manager()
                .create_session(
                    std::env::temp_dir().join("models-read-keyless"),
                    "keyless".to_owned(),
                    SessionType::User,
                )
                .await
                .expect("a chat")
                .id;
            let params = json!({"include_unconfigured": true});

            let public = call(
                &session,
                ModelsTool::Read,
                "status",
                params.clone(),
                CallCapability::public_enforced(),
            )
            .await
            .expect("a public chat reads status");
            let rows = private_rows(&public);
            assert!(!rows.is_empty(), "no private row to read: {public}");
            for row in &rows {
                assert_eq!(row["reduced"], true, "{row}");
                assert!(row.get("destination").is_none(), "{row}");
                assert!(row.get("model").is_none(), "{row}");
            }

            let private = call(
                &session,
                ModelsTool::Read,
                "status",
                params,
                private_capability().await,
            )
            .await
            .expect("a private chat reads status");
            let rows = private_rows(&private);
            assert!(!rows.is_empty(), "{private}");
            for row in &rows {
                assert_eq!(row["reduced"], false, "{row}");
            }
            assert!(
                rows.iter().any(|row| row.get("destination").is_some()),
                "a private chat read no private row's address: {private}"
            );

            // A change needs a person's proof, which no caller here can give: no card opens.
            let change = call(
                &session,
                ModelsTool::Change,
                "set_default",
                json!({"provider": "ollama", "model": "qwen3.8:27b"}),
                private_capability().await,
            )
            .await;
            assert_eq!(
                change.expect_err("a keyless daemon changes nothing"),
                tool_host::CHANGE_UNAVAILABLE
            );
            assert!(PendingUserActions::global()
                .pending_cards_for_session(&session)
                .is_empty());
        });
}
