use std::collections::BTreeMap;

use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    routing::{delete, get},
    Json, Router,
};
use biorouter::providers::base::ConfigKey;
use biorouter::providers::{
    provider_profile_metadata,
    provider_profiles::{
        self, profile_config_keys, ProfileError, ProviderProfile as StoredProfile,
    },
    providers,
};
use biorouter_server::auth::is_provider_choice_proven;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

type RouteError = (StatusCode, String);

#[derive(Serialize, ToSchema)]
pub struct ProviderProfile {
    provider: String,
    alias: String,
    selector: String,
    settings: BTreeMap<String, String>,
    configured_secrets: Vec<String>,
}

impl From<StoredProfile> for ProviderProfile {
    fn from(profile: StoredProfile) -> Self {
        Self {
            selector: profile.selector(),
            provider: profile.provider,
            alias: profile.alias,
            settings: profile.settings,
            configured_secrets: profile.configured_secrets.into_iter().collect(),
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
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpsertProviderProfile {
    provider: String,
    alias: String,
    values: BTreeMap<String, String>,
}

fn profile_error(error: ProfileError) -> RouteError {
    let status = match error {
        ProfileError::InvalidSelector | ProfileError::InvalidConfigKey => StatusCode::BAD_REQUEST,
        ProfileError::NotFound => StatusCode::NOT_FOUND,
        ProfileError::Changed | ProfileError::InUse => StatusCode::CONFLICT,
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
pub async fn list_provider_profiles() -> Result<Json<ProviderProfiles>, RouteError> {
    let mut eligible = Vec::new();
    for (metadata, _) in providers().await {
        let name = metadata.name;
        if name.contains('@') {
            continue;
        }
        if let Ok(metadata) = provider_profile_metadata(&name).await {
            eligible.push(ProviderProfileProvider {
                native: matches!(name.as_str(), "claude_code" | "codex"),
                config_keys: profile_config_keys(&name, &metadata.config_keys),
                provider: name,
            });
        }
    }

    let profiles = provider_profiles::list_profiles()
        .map_err(profile_error)?
        .into_iter()
        .map(ProviderProfile::from)
        .collect();
    Ok(Json(ProviderProfiles {
        profiles,
        providers: eligible,
    }))
}

#[utoipa::path(
    post,
    path = "/config/provider_profiles",
    request_body = UpsertProviderProfile,
    responses(
        (status = 200, description = "Saved account with redacted credentials", body = ProviderProfile),
        (status = 400, description = "Invalid profile or field", body = String),
        (status = 403, description = "This action requires a person", body = String),
        (status = 409, description = "The profile changed during the update", body = String)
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
    let profile = provider_profiles::save_profile(
        &request.provider,
        &request.alias,
        &metadata.config_keys,
        request.values,
    )
    .map_err(profile_error)?;
    Ok(Json(profile.into()))
}

#[utoipa::path(
    delete,
    path = "/config/provider_profiles/{provider}/{alias}",
    params(
        ("provider" = String, Path, description = "Base provider ID"),
        ("alias" = String, Path, description = "Account alias")
    ),
    responses(
        (status = 204, description = "Provider account removed"),
        (status = 403, description = "This action requires a person", body = String),
        (status = 404, description = "The profile does not exist", body = String),
        (status = 409, description = "The profile is in use as the default", body = String)
    )
)]
pub async fn delete_provider_profile(
    headers: HeaderMap,
    Path((provider, alias)): Path<(String, String)>,
) -> Result<StatusCode, RouteError> {
    require_person(&headers)?;
    let selector = format!("{provider}@{alias}");
    provider_profiles::delete_profile(&selector).map_err(profile_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router {
    Router::new()
        .route(
            "/config/provider_profiles",
            get(list_provider_profiles).post(upsert_provider_profile),
        )
        .route(
            "/config/provider_profiles/{provider}/{alias}",
            delete(delete_provider_profile),
        )
}
