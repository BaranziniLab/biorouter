use std::collections::BTreeMap;

use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
    Json, Router,
};
use biorouter::model_setup::{reduce_address, AddressStanding};
use biorouter::privacy::ProviderTier;
use biorouter::providers::base::ConfigKey;
use biorouter::providers::coding_agent::accounts::{
    self, AccountError, CodingAgentAccount, SignOut,
};
use biorouter::providers::{
    provider_profile_metadata,
    provider_profiles::{
        self, profile_config_keys, AccountNames, ProfileError, ProviderProfile as StoredProfile,
    },
    providers,
};
use biorouter::session::SessionManager;
use biorouter_server::auth::{is_provider_choice_proven, user_action_proof, UserActionProof};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::routes::session_reach::http_caller;

type RouteError = (StatusCode, String);

#[derive(Serialize, ToSchema)]
pub struct ProviderProfile {
    provider: String,
    alias: String,
    selector: String,
    /// The name the person gave the account ("Lab"), if any. Shown instead of the alias.
    name: Option<String>,
    settings: BTreeMap<String, String>,
    configured_secrets: Vec<String>,
    /// The settings are withheld: a private account read without private standing.
    reduced: bool,
    /// How many saved chats are on this account, for the line a removal's confirmation shows
    /// ("Chats on it (2) will ask you to choose another model"). A count, never a chat's name.
    /// Absent on a reduced row: a private account's use is withheld with its settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    chats: Option<u64>,
}

impl ProviderProfile {
    fn from_stored(profile: StoredProfile, names: &AccountNames) -> Self {
        Self {
            name: names.of(&profile).map(str::to_string),
            selector: profile.selector(),
            provider: profile.provider,
            alias: profile.alias,
            settings: profile.settings,
            configured_secrets: profile.configured_secrets.into_iter().collect(),
            reduced: false,
            chats: None,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct ProviderProfileProvider {
    provider: String,
    config_keys: Vec<ConfigKey>,
    native: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderProfiles {
    profiles: Vec<ProviderProfile>,
    providers: Vec<ProviderProfileProvider>,
    /// Main accounts the person named (decision P-10), by provider id: `{"claude_code": "Home"}`.
    main_names: BTreeMap<String, String>,
}

/// Save an account. A new account the person named is sent with `name` and no `alias`: its
/// alias is derived once from the name. An existing account is sent with its `alias`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpsertProviderProfile {
    provider: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    name: Option<String>,
    values: BTreeMap<String, String>,
}

/// Rename an account (`provider@alias`) or name a provider's main account (its provider id).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameProviderAccount {
    target: String,
    name: String,
}

fn profile_error(error: ProfileError) -> RouteError {
    let status = match error {
        ProfileError::InvalidSelector
        | ProfileError::InvalidConfigKey
        | ProfileError::InvalidName => StatusCode::BAD_REQUEST,
        ProfileError::NotFound => StatusCode::NOT_FOUND,
        ProfileError::Changed | ProfileError::InUse | ProfileError::NameTaken(_) => {
            StatusCode::CONFLICT
        }
        ProfileError::Storage => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

fn require_person(headers: &HeaderMap) -> Result<(), RouteError> {
    if !is_provider_choice_proven(headers) {
        return Err((
            StatusCode::FORBIDDEN,
            "Change provider profiles in Biorouter Settings or in a terminal on the host.".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/config/provider_profiles",
    responses((status = 200, description = "Provider accounts and supported providers", body = ProviderProfiles))
)]
pub async fn list_provider_profiles(
    headers: HeaderMap,
) -> Result<Json<ProviderProfiles>, RouteError> {
    let mut eligible = Vec::new();
    let mut private = Vec::new();
    for (metadata, _) in providers().await {
        let name = metadata.name;
        if name.contains('@') {
            continue;
        }
        if metadata.tier == ProviderTier::Private {
            private.push(name.clone());
        }
        if let Ok(metadata) = provider_profile_metadata(&name).await {
            eligible.push(ProviderProfileProvider {
                native: matches!(name.as_str(), "claude_code" | "codex"),
                config_keys: profile_config_keys(&name, &metadata.config_keys),
                provider: name,
            });
        }
    }

    // A private account's settings (its address among them) and how many chats use it are
    // withheld from a caller without private standing, as other model-setup reads are. Names are
    // the person's labels and stay.
    let standing = http_caller(&headers).await.model_details_standing();
    let names = provider_profiles::account_names();
    let sessions = SessionManager::instance();
    let mut profiles = Vec::new();
    for profile in provider_profiles::list_profiles().map_err(profile_error)? {
        let mut profile = ProviderProfile::from_stored(profile, &names);
        if !standing && private.contains(&profile.provider) {
            profile.settings.clear();
            profile.reduced = true;
            profiles.push(profile);
            continue;
        }
        profile.chats = Some(
            sessions
                .count_sessions_on_provider(&profile.selector)
                .await
                .unwrap_or(0),
        );
        profiles.push(profile);
    }
    Ok(Json(ProviderProfiles {
        profiles,
        providers: eligible,
        main_names: names.main,
    }))
}

#[utoipa::path(
    post,
    path = "/config/provider_profiles",
    request_body = UpsertProviderProfile,
    responses(
        (status = 200, description = "Saved account with redacted credentials", body = ProviderProfile),
        (status = 400, description = "Invalid profile, name or field", body = String),
        (status = 403, description = "This action requires a person", body = String),
        (status = 409, description = "The profile changed during the update, or the name is taken", body = String)
    )
)]
pub async fn upsert_provider_profile(
    headers: HeaderMap,
    Json(request): Json<UpsertProviderProfile>,
) -> Result<Json<ProviderProfile>, RouteError> {
    require_person(&headers)?;
    let metadata = provider_profile_metadata(&request.provider)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let alias = request.alias.filter(|alias| !alias.is_empty());
    let profile = match (alias, request.name) {
        (None, Some(name)) => provider_profiles::create_account(
            &request.provider,
            &metadata.display_name,
            &name,
            &metadata.config_keys,
            request.values,
        )
        .map_err(profile_error)?,
        (Some(alias), name) => {
            if let Some(name) = &name {
                provider_profiles::clean_account_name(name).map_err(profile_error)?;
            }
            let profile = provider_profiles::save_profile(
                &request.provider,
                &alias,
                &metadata.config_keys,
                request.values,
            )
            .map_err(profile_error)?;
            if let Some(name) = name {
                provider_profiles::rename_account(
                    &profile.selector(),
                    &metadata.display_name,
                    &name,
                )
                .map_err(profile_error)?;
            }
            profile
        }
        (None, None) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Name the account, or give the alias of the account to update.".into(),
            ))
        }
    };
    // A Claude Code or Codex account gets its folder at once, so it reads "Not signed in"
    // rather than unknown before anyone signs in.
    provider_profiles::provision_native_home(&profile).map_err(profile_error)?;
    Ok(Json(ProviderProfile::from_stored(
        profile,
        &provider_profiles::account_names(),
    )))
}

#[utoipa::path(
    post,
    path = "/config/provider_profiles/rename",
    request_body = RenameProviderAccount,
    responses(
        (status = 204, description = "The account's name was saved"),
        (status = 400, description = "Not a name, or not an account", body = String),
        (status = 403, description = "This action requires a person", body = String),
        (status = 404, description = "The account does not exist", body = String),
        (status = 409, description = "The provider already has an account of that name", body = String)
    )
)]
pub async fn rename_provider_account(
    headers: HeaderMap,
    Json(request): Json<RenameProviderAccount>,
) -> Result<StatusCode, RouteError> {
    require_person(&headers)?;
    let provider = provider_profiles::parse_profile_selector(&request.target)
        .map_err(profile_error)?
        .map_or(request.target.as_str(), |(provider, _)| provider);
    let metadata = provider_profile_metadata(provider)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    provider_profiles::rename_account(&request.target, &metadata.display_name, &request.name)
        .map_err(profile_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, IntoParams)]
pub struct RemoveProviderAccountQuery {
    /// Remove a Claude Code or Codex account without signing it out, after a removal that
    /// could not sign it out ("Remove anyway").
    #[serde(default)]
    anyway: bool,
}

/// An account action's refusal. A sign-out that could not finish is 424, so the page can offer
/// "Remove anyway"; a main account and an account in use are 409.
fn account_error(error: AccountError) -> RouteError {
    let message = error.to_string();
    let status = match error {
        AccountError::Profile(profile) => profile_error(profile).0,
        AccountError::NotAnAccount => StatusCode::BAD_REQUEST,
        AccountError::MainAccount(_) => StatusCode::CONFLICT,
        ref error if error.may_remove_anyway() => StatusCode::FAILED_DEPENDENCY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, message)
}

#[utoipa::path(
    delete,
    path = "/config/provider_profiles/{provider}/{alias}",
    params(
        ("provider" = String, Path, description = "Base provider ID"),
        ("alias" = String, Path, description = "Account alias"),
        RemoveProviderAccountQuery
    ),
    responses(
        (status = 204, description = "Provider account removed: signed out first for Claude Code and Codex, then its definition, folder and name"),
        (status = 403, description = "This action requires a person", body = String),
        (status = 404, description = "The profile does not exist", body = String),
        (status = 409, description = "The profile is the default, worker or Crew task model", body = String),
        (status = 424, description = "The account could not be signed out; it may be removed anyway", body = String)
    )
)]
pub async fn delete_provider_profile(
    headers: HeaderMap,
    Path((provider, alias)): Path<(String, String)>,
    Query(query): Query<RemoveProviderAccountQuery>,
) -> Result<StatusCode, RouteError> {
    require_person(&headers)?;
    let selector = format!("{provider}@{alias}");
    let sign_out = if query.anyway {
        SignOut::Skip
    } else {
        SignOut::First
    };
    accounts::remove_account(&selector, sign_out)
        .await
        .map_err(account_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/config/provider_profiles/{provider}/{alias}/sign_out",
    params(
        ("provider" = String, Path, description = "`claude_code` or `codex`"),
        ("alias" = String, Path, description = "Account alias")
    ),
    responses(
        (status = 200, description = "The account after the vendor's own sign-out ran under its folder", body = CodingAgentAccount),
        (status = 403, description = "This action requires a person", body = String),
        (status = 404, description = "The account does not exist", body = String),
        (status = 409, description = "A main account, which Biorouter never signs out", body = String),
        (status = 424, description = "The sign-out could not be confirmed", body = String)
    )
)]
pub async fn sign_out_provider_account(
    headers: HeaderMap,
    Path((provider, alias)): Path<(String, String)>,
) -> Result<Json<CodingAgentAccount>, RouteError> {
    require_person(&headers)?;
    let selector = format!("{provider}@{alias}");
    let row = accounts::sign_out(&selector).await.map_err(account_error)?;
    let standing = match user_action_proof(&headers) {
        UserActionProof::Proven => AddressStanding::Person,
        _ => AddressStanding::Other,
    };
    Ok(Json(reduce_address(row, standing)))
}

pub fn routes() -> Router {
    Router::new()
        .route(
            "/config/provider_profiles",
            get(list_provider_profiles).post(upsert_provider_profile),
        )
        .route(
            "/config/provider_profiles/rename",
            post(rename_provider_account),
        )
        .route(
            "/config/provider_profiles/{provider}/{alias}",
            delete(delete_provider_profile),
        )
        .route(
            "/config/provider_profiles/{provider}/{alias}/sign_out",
            post(sign_out_provider_account),
        )
}
