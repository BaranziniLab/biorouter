//! Whether the coding-agent CLIs are installed and signed in, which models they
//! offer, and updating them.
//!
//! The settings card needs three facts per provider — is the binary there, which
//! version, and is the user signed in with a *subscription* rather than an API key —
//! and none of them can be answered from configuration alone. Each requires
//! spawning the CLI or reading its credential store, which is exactly why they are
//! not answered by the provider's `from_env`: `GET /config/providers` constructs
//! every configured provider under a three-second timeout to sample its tier, and a
//! probe there would stall the whole settings page.
//!
//! * `GET /coding_agents/status`: install and sign-in state, from a probe of the
//!   last few seconds when there is one (`discovery::Freshness::Recent`), so the
//!   pages that read it on every mount do not start four processes each time;
//!   `?refresh=true` (a person's "Check again", and the check after setup) asks
//!   both CLIs now. Starts a model-list
//!   refresh (not awaited) for an installed, signed-in CLI whose list was read
//!   under another version or never, and whose last refresh did not just fail.
//! * `GET /coding_agents/{provider}/catalog`: the model list with where it came
//!   from and why (`?refresh=true` asks the CLI again). The desktop's pickers
//!   read it for a coding agent whose provider declares a live list.
//! * `POST /coding_agents/{provider}/update`: the vendor's own updater, behind the
//!   user-action proof every time. A model or the plain API secret cannot start
//!   it, and a daemon that holds no key (`biorouter serve`) refuses it with a
//!   sentence, never an empty 403.
//!
//! Nothing here reads or returns a credential. The probe asks the CLI what it thinks
//! its own state is; the token stays between the user and the vendor.

use std::path::Path as FsPath;

use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use biorouter_server::auth::{user_action_proof, UserActionProof};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use utoipa::{IntoParams, ToSchema};

use biorouter::model_setup::{reduce_address, AddressStanding};
use biorouter::providers::coding_agent::accounts::{self, AccountError, CodingAgentAccount};
use biorouter::providers::coding_agent::catalog::{self, CatalogRead};
use biorouter::providers::coding_agent::discovery::{
    self, AgentAvailability, CodingAgentKind, Freshness, Probed,
};
use biorouter::providers::coding_agent::update::{self, UpdateReport};
use biorouter::providers::provider_profiles::parse_profile_selector;

use crate::routes::errors::ErrorResponse;

/// Refused to a caller that holds the daemon secret but not the user-action key.
pub const UPDATE_NEEDS_USER: &str = "Only the person using Biorouter can update a coding-agent \
     CLI. A model or an ordinary API credential cannot start it.";
/// Refused on a daemon that holds no user-action key, the one `biorouter serve`
/// starts: no person can be proven here, so the update cannot be approved.
pub const UPDATE_NO_USER_KEY: &str = "This backend cannot ask a person to approve an update. \
     Update the CLI in the desktop app, or run its update command in a terminal on this \
     computer.";

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodingAgentStatusResponse {
    pub agents: Vec<AgentAvailability>,
}

#[derive(Deserialize, IntoParams)]
pub struct CodingAgentStatusQuery {
    /// Ask both CLIs now, and every named profile on its next read, rather than
    /// answer from a probe of the last few seconds. For a person's explicit
    /// check, never for a read on mount.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Deserialize, IntoParams)]
pub struct CodingAgentCatalogQuery {
    /// Ask the CLI again even when the list Biorouter holds is fresh.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodingAgentUpdateResponse {
    /// One plain sentence saying what happened.
    pub summary: String,
    pub report: UpdateReport,
}

/// Who may see an account's full address and folder: the person, on a request
/// carrying the user-action proof. Everyone else gets the hint.
fn address_standing(headers: &HeaderMap) -> AddressStanding {
    match user_action_proof(headers) {
        UserActionProof::Proven => AddressStanding::Person,
        _ => AddressStanding::Other,
    }
}

#[utoipa::path(
    get,
    path = "/coding_agents/status",
    params(CodingAgentStatusQuery),
    responses(
        (status = 200, description = "Install and sign-in state for each coding-agent CLI. The signed-in address is whole only with the user-action proof, otherwise its hint", body = CodingAgentStatusResponse)
    ),
)]
async fn coding_agents_status(
    headers: HeaderMap,
    Query(query): Query<CodingAgentStatusQuery>,
) -> Json<CodingAgentStatusResponse> {
    let freshness = if query.refresh {
        // A person checking again has probably just signed in or out, in a
        // terminal Biorouter cannot watch: every answer kept for either CLI is
        // stale, a named profile's included.
        for kind in CodingAgentKind::all() {
            discovery::forget_probes(kind);
        }
        Freshness::Now
    } else {
        Freshness::Recent
    };
    let probed = discovery::probe_all_with(freshness).await;
    refresh_stale_catalogs(&probed);
    for probed in &probed {
        accounts::record_main(probed.availability.kind, &probed.availability.auth);
    }
    let standing = address_standing(&headers);
    Json(CodingAgentStatusResponse {
        agents: probed
            .into_iter()
            .map(|probed| reduce_address(probed.availability, standing))
            .collect(),
    })
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodingAgentAccountsResponse {
    pub accounts: Vec<CodingAgentAccount>,
}

#[utoipa::path(
    get,
    path = "/coding_agents/accounts",
    responses(
        (status = 200, description = "Every stored Claude Code and Codex account with its last known state. An account with no state is read, at most once every 30 seconds", body = CodingAgentAccountsResponse)
    ),
)]
async fn coding_agent_accounts(headers: HeaderMap) -> Json<CodingAgentAccountsResponse> {
    let standing = address_standing(&headers);
    let accounts = accounts::list_for_page()
        .await
        .into_iter()
        .map(|row| reduce_address(row, standing))
        .collect();
    Json(CodingAgentAccountsResponse { accounts })
}

#[utoipa::path(
    get,
    path = "/coding_agents/accounts/{account}/status",
    params(
        ("account" = String, Path, description = "A stored account (`claude_code@lab`), or a main account's provider id")
    ),
    responses(
        (status = 200, description = "That one account's state, read now (a reading under two seconds old is reused)", body = CodingAgentAccount),
        (status = 404, description = "Not a Claude Code or Codex account")
    ),
)]
async fn coding_agent_account_status(
    headers: HeaderMap,
    Path(account): Path<String>,
) -> Result<Json<CodingAgentAccount>, ErrorResponse> {
    let standing = address_standing(&headers);
    let row = accounts::probe_status(&account)
        .await
        .map_err(|error| account_error(&account, error))?;
    Ok(Json(reduce_address(row, standing)))
}

/// An account route's refusal: an id that names no account is 404; the rest
/// are 409 with the sentence.
pub(crate) fn account_error(account: &str, error: AccountError) -> ErrorResponse {
    let status = match &error {
        AccountError::NotAnAccount
        | AccountError::Profile(biorouter::providers::provider_profiles::ProfileError::NotFound)
        | AccountError::Profile(
            biorouter::providers::provider_profiles::ProfileError::InvalidSelector,
        ) => {
            return not_a_coding_agent(account);
        }
        _ => StatusCode::CONFLICT,
    };
    ErrorResponse {
        status,
        message: error.to_string(),
    }
}

/// Start a list refresh, not awaited, for every installed and signed-in CLI
/// whose list was read under another binary or version, or never, unless a
/// refresh for that binary and version did not list in the last
/// [`catalog::NOT_LISTED_FOR`] (`catalog::needs_refresh`): a CLI with no
/// `model/list`, or a silent one, would otherwise start a child on every status
/// request. The status answer does not wait, and the next picker opens on the
/// new list. A probe that started at `auth_checked_at` and saw a subscription
/// sign-in first ends a sign-out the catalog remembered from before it, which is
/// what makes "Check again" after signing in show the account's list at once.
/// A recent answer carries the time it was really asked, so it never ends a
/// sign-out remembered after it.
fn refresh_stale_catalogs(probed: &[Probed]) {
    for Probed {
        availability: agent,
        auth_checked_at,
    } in probed
    {
        let Some(path) = agent.path.as_deref() else {
            continue;
        };
        if !agent.auth.is_subscription() {
            continue;
        }
        catalog::observed_signed_in(agent.kind, None, *auth_checked_at);
        if !catalog::needs_refresh(
            agent.kind,
            FsPath::new(path),
            None,
            agent.version.as_deref(),
        ) {
            continue;
        }
        let provider_id = agent.provider_id.clone();
        tokio::spawn(async move {
            if let Ok(provider) =
                biorouter::providers::create_with_default_model(&provider_id).await
            {
                let _ = provider.model_catalogue().await;
            }
        });
    }
}

/// The coding-agent CLI a provider name or profile selector (`codex@work`) runs.
fn coding_agent_kind(name: &str) -> Option<CodingAgentKind> {
    let base = match parse_profile_selector(name) {
        Ok(Some((base, _))) => base,
        Ok(None) => name,
        Err(_) => return None,
    };
    CodingAgentKind::from_provider_id(base)
}

fn not_a_coding_agent(name: &str) -> ErrorResponse {
    ErrorResponse {
        status: StatusCode::NOT_FOUND,
        message: format!("`{name}` is not a coding-agent provider."),
    }
}

#[utoipa::path(
    get,
    path = "/coding_agents/{provider}/catalog",
    params(
        ("provider" = String, Path, description = "A coding-agent provider (`codex`, `claude_code`) or one of its profiles (`codex@work`)"),
        CodingAgentCatalogQuery
    ),
    responses(
        (status = 200, description = "The models the CLI offers, where the list came from and why", body = CatalogRead),
        (status = 404, description = "Not a coding-agent provider, or one that does not read its list from the CLI"),
        (status = 409, description = "The CLI cannot be started")
    ),
)]
async fn coding_agent_catalog(
    Path(provider): Path<String>,
    Query(query): Query<CodingAgentCatalogQuery>,
) -> Result<Json<CatalogRead>, ErrorResponse> {
    let kind = coding_agent_kind(&provider).ok_or_else(|| not_a_coding_agent(&provider))?;
    let built = biorouter::providers::create_with_default_model(&provider)
        .await
        .map_err(|error| ErrorResponse {
            status: StatusCode::CONFLICT,
            message: format!("{} cannot be started: {error}", kind.display_name()),
        })?;
    let reading = built.model_catalogue();
    let read = if query.refresh {
        catalog::with_picker_wait(catalog::with_forced_refresh(reading)).await
    } else {
        catalog::with_picker_wait(reading).await
    };
    match read {
        Ok(Some(read)) => Ok(Json(read)),
        Ok(None) => Err(ErrorResponse {
            status: StatusCode::NOT_FOUND,
            message: format!(
                "{} does not read its model list from the CLI in this build.",
                kind.display_name()
            ),
        }),
        Err(error) => Err(ErrorResponse {
            status: StatusCode::CONFLICT,
            message: error.to_string(),
        }),
    }
}

/// The update needs a person, every time: the user-action proof, which neither
/// a model nor the plain daemon secret can present. Not SD-18's served-page
/// proof: a `biorouter serve` page cannot update the server's CLIs.
fn require_person(proof: UserActionProof) -> Result<(), ErrorResponse> {
    match proof {
        UserActionProof::Proven => Ok(()),
        UserActionProof::Unproven => Err(ErrorResponse {
            status: StatusCode::FORBIDDEN,
            message: UPDATE_NEEDS_USER.into(),
        }),
        UserActionProof::NoKeyInstalled => Err(ErrorResponse {
            status: StatusCode::FORBIDDEN,
            message: UPDATE_NO_USER_KEY.into(),
        }),
    }
}

#[utoipa::path(
    post,
    path = "/coding_agents/{provider}/update",
    params(
        ("provider" = String, Path, description = "The coding-agent provider whose CLI to update (`codex`, `claude_code`; a profile updates the same CLI)")
    ),
    responses(
        (status = 200, description = "What the vendor's updater did, and the model list read after it", body = CodingAgentUpdateResponse),
        (status = 403, description = "The user-action proof is required"),
        (status = 404, description = "Not a coding-agent provider")
    ),
)]
async fn coding_agent_update(
    headers: HeaderMap,
    Path(provider): Path<String>,
) -> Result<Json<CodingAgentUpdateResponse>, ErrorResponse> {
    require_person(user_action_proof(&headers))?;
    let kind = coding_agent_kind(&provider).ok_or_else(|| not_a_coding_agent(&provider))?;
    // The updater runs in its own task, so a request the desktop drops (Stop,
    // a closed window) cancels it through the guard and the task still ends
    // the whole process group rather than leaving an installer running.
    let cancel = CancellationToken::new();
    let _cancel_on_drop = cancel.clone().drop_guard();
    let report = tokio::spawn(update::update_cli(kind, cancel))
        .await
        .map_err(|error| ErrorResponse::internal(format!("the update did not finish: {error}")))?;
    Ok(Json(CodingAgentUpdateResponse {
        summary: report.summary(),
        report,
    }))
}

pub fn routes(state: std::sync::Arc<crate::state::AppState>) -> Router {
    Router::new()
        .route("/coding_agents/status", get(coding_agents_status))
        .route("/coding_agents/accounts", get(coding_agent_accounts))
        .route(
            "/coding_agents/accounts/{account}/status",
            get(coding_agent_account_status),
        )
        .route(
            "/coding_agents/{provider}/catalog",
            get(coding_agent_catalog),
        )
        .route(
            "/coding_agents/{provider}/update",
            post(coding_agent_update),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// The route answers on a machine with neither CLI installed, and answers for
    /// **both** providers rather than omitting the missing one — the card needs a
    /// row to render "not installed" into.
    #[tokio::test]
    async fn status_reports_every_agent_even_when_none_is_installed() {
        let app = Router::new().route("/coding_agents/status", get(coding_agents_status));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/coding_agents/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);

        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let agents = value["agents"].as_array().expect("agents is an array");
        assert_eq!(agents.len(), 2, "both providers must always be reported");

        let ids: Vec<&str> = agents
            .iter()
            .map(|a| a["providerId"].as_str().unwrap_or_default())
            .collect();
        assert!(
            ids.contains(&"claude_code") && ids.contains(&"codex"),
            "{ids:?}"
        );

        for agent in agents {
            // The card switches on this, so it must always be present and tagged.
            assert!(
                agent["auth"]["state"].is_string(),
                "every agent needs an auth state: {agent}"
            );
            // The two remediation strings are what the card renders; an empty one
            // would leave the user with nothing to do.
            assert!(!agent["loginCommand"]
                .as_str()
                .unwrap_or_default()
                .is_empty());
            assert!(!agent["installHint"].as_str().unwrap_or_default().is_empty());
        }
    }

    /// A person's "Check again" asks with `?refresh=true`; the route takes it,
    /// and both spellings answer for both providers.
    #[tokio::test]
    async fn status_takes_an_explicit_refresh() {
        for uri in [
            "/coding_agents/status?refresh=true",
            "/coding_agents/status?refresh=false",
        ] {
            let app = Router::new().route("/coding_agents/status", get(coding_agents_status));
            let response = app
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["agents"].as_array().map(Vec::len), Some(2), "{uri}");
        }
    }

    #[test]
    fn a_profile_selector_runs_its_providers_cli() {
        assert_eq!(coding_agent_kind("codex"), Some(CodingAgentKind::Codex));
        assert_eq!(
            coding_agent_kind("codex@work"),
            Some(CodingAgentKind::Codex)
        );
        assert_eq!(
            coding_agent_kind("claude_code"),
            Some(CodingAgentKind::ClaudeCode)
        );
        assert_eq!(coding_agent_kind("openai"), None);
        assert_eq!(coding_agent_kind("openai@work"), None);
    }

    async fn call(method: &str, uri: &str, user_key: Option<&str>) -> (StatusCode, String) {
        let app = Router::new()
            .route(
                "/coding_agents/{provider}/catalog",
                get(coding_agent_catalog),
            )
            .route(
                "/coding_agents/{provider}/update",
                post(coding_agent_update),
            );
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(key) = user_key {
            builder = builder.header("X-User-Action", key);
        }
        let response = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A request that proves no person never starts the updater, on either kind
    /// of daemon: a 403 with a sentence, never an empty one. Which sentence
    /// depends on whether this binary holds a digest (another module's tests
    /// install one), so each is pinned in its own binary:
    /// `tests/coding_agent_update_keyed.rs` and
    /// `tests/coding_agent_update_no_user_key.rs`.
    #[tokio::test]
    async fn an_unproven_update_is_refused_with_a_sentence() {
        for key in [None, Some("not-the-key")] {
            let (status, body) = call("POST", "/coding_agents/codex/update", key).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let message: serde_json::Value = serde_json::from_str(&body).unwrap();
            let message = message["message"].as_str().unwrap_or_default();
            assert!(
                message == UPDATE_NO_USER_KEY || message == UPDATE_NEEDS_USER,
                "{message}"
            );
        }
        // The proof is asked before anything about the provider is said.
        let (status, _) = call("POST", "/coding_agents/openai/update", None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// Each refusal names its own reason: a daemon that holds a key says only a
    /// person can start it, one that holds none says it cannot ask a person.
    #[test]
    fn each_refusal_names_its_reason() {
        assert!(require_person(UserActionProof::Proven).is_ok());
        let unproven = require_person(UserActionProof::Unproven).unwrap_err();
        assert_eq!(unproven.status, StatusCode::FORBIDDEN);
        assert_eq!(unproven.message, UPDATE_NEEDS_USER);
        let keyless = require_person(UserActionProof::NoKeyInstalled).unwrap_err();
        assert_eq!(keyless.status, StatusCode::FORBIDDEN);
        assert_eq!(keyless.message, UPDATE_NO_USER_KEY);
    }

    #[tokio::test]
    async fn the_catalog_answers_only_for_a_coding_agent() {
        let (status, body) = call("GET", "/coding_agents/openai/catalog", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(body.contains("not a coding-agent provider"), "{body}");
    }

    /// No field of the response may carry a credential. Asserted on the serialised
    /// body rather than by reading the struct, because the wire form is what leaves
    /// the process.
    #[tokio::test]
    async fn the_response_never_carries_a_token() {
        let agents = discovery::probe_all().await;
        let body = serde_json::to_string(&CodingAgentStatusResponse { agents }).unwrap();
        let lowered = body.to_lowercase();
        for forbidden in [
            "access_token",
            "refresh_token",
            "id_token",
            "bearer",
            "api_key",
        ] {
            assert!(
                !lowered.contains(forbidden),
                "the status response must never carry `{forbidden}`: {body}"
            );
        }
    }
}
