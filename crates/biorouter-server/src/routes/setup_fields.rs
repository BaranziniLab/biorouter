//! `GET /config/setup_fields/{target}`: the one list of setup fields
//! (`biorouter::providers::setup_fields`) with the target's own current values, for
//! the account dialog, the first setup and any other surface that asks what a
//! provider's setup holds.
//!
//! The target is a provider id (its main setup), an account id (`openai@work`, that
//! account's own settings, never the global ones), or a provider id with
//! `?account=new` (a second account that is not saved yet, prefilled with defaults).
//! A secret is served as `saved: true|false` only. A private target's values are
//! withheld from a caller without private standing, as other model-setup reads are.

use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use biorouter::config::Config;
use biorouter::privacy::ProviderTier;
use biorouter::providers::base::{ProviderMetadata, ProviderType};
use biorouter::providers::provider_profiles::{get_profile, parse_profile_selector};
use biorouter::providers::setup_fields::{
    account_difference_line, account_fields_for, first_setup_fields_for, FieldKind, FieldPlace,
    SetupField,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::routes::session_reach::http_caller;

type RouteError = (StatusCode, String);

/// One setup field and the target's own value for it.
#[derive(Debug, Serialize, ToSchema)]
pub struct TargetSetupField {
    pub field: SetupField,
    /// The current value of a setting or address; never a secret's.
    pub value: Option<String>,
    /// For a secret: whether one is saved for this target.
    pub saved: bool,
}

/// What `GET /config/setup_fields/{target}` answers.
#[derive(Debug, Serialize, ToSchema)]
pub struct SetupFieldsResponse {
    pub target: String,
    /// The provider the target belongs to.
    pub provider: String,
    /// Whether the target is an account (saved or new) rather than the main setup.
    pub account: bool,
    /// The fields, in order, Hidden ones left out: they are sealed, never asked.
    pub fields: Vec<TargetSetupField>,
    /// The documented line for a field a second account asks differently.
    pub difference: Option<String>,
    /// Values withheld: a private target read without private standing.
    pub reduced: bool,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct SetupFieldsQuery {
    /// `new` for a second account that is not saved yet.
    pub account: Option<String>,
}

async fn base(provider: &str) -> Option<(ProviderMetadata, ProviderType)> {
    biorouter::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider)
}

fn setting_text(value: serde_json::Value) -> Option<String> {
    let text = match value {
        serde_json::Value::String(text) => text,
        serde_json::Value::Null => return None,
        other => other.to_string(),
    };
    (!text.trim().is_empty()).then_some(text)
}

#[utoipa::path(
    get,
    path = "/config/setup_fields/{target}",
    params(
        ("target" = String, Path, description = "A provider id or an account id"),
        SetupFieldsQuery
    ),
    responses(
        (status = 200, description = "The target's setup fields and values", body = SetupFieldsResponse),
        (status = 400, description = "The target cannot hold accounts", body = String),
        (status = 404, description = "Unknown provider or account", body = String)
    )
)]
pub async fn get_setup_fields(
    headers: HeaderMap,
    Path(target): Path<String>,
    Query(query): Query<SetupFieldsQuery>,
) -> Result<Json<SetupFieldsResponse>, RouteError> {
    let selector = parse_profile_selector(&target)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?
        .map(|(provider, _)| provider.to_string());
    let new_account = match query.account.as_deref() {
        None => false,
        Some("new") if selector.is_none() => true,
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Ask for a new account as ?account=new on a provider id.".into(),
            ))
        }
    };
    let provider = selector.clone().unwrap_or_else(|| target.clone());
    let (metadata, kind) = base(&provider)
        .await
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Unknown provider: {provider}")))?;
    let account = selector.is_some() || new_account;
    let fields: Vec<SetupField> = if account {
        account_fields_for(&metadata, kind).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!("{} does not support accounts", metadata.display_name),
            )
        })?
    } else {
        first_setup_fields_for(&metadata.name, &metadata.config_keys)
    };

    let profile = match &selector {
        Some(_) => Some(
            get_profile(&target).map_err(|error| (StatusCode::NOT_FOUND, error.to_string()))?,
        ),
        None => None,
    };
    let config = Config::global();
    let reduced = metadata.tier == ProviderTier::Private
        && !http_caller(&headers).await.model_details_standing();
    let fields = fields
        .into_iter()
        .filter(|field| field.place != FieldPlace::Hidden)
        .map(|field| {
            let secret = field.kind == FieldKind::Secret;
            let (value, saved) = match (&profile, new_account) {
                (_, true) => (None, false),
                (Some(profile), _) if secret => {
                    (None, profile.configured_secrets.contains(&field.key))
                }
                (Some(profile), _) => (profile.settings.get(&field.key).cloned(), false),
                (None, _) if secret => (
                    None,
                    config
                        .get_secret::<serde_json::Value>(&field.key)
                        .is_ok(),
                ),
                (None, _) => (
                    config
                        .get_param::<serde_json::Value>(&field.key)
                        .ok()
                        .and_then(setting_text),
                    false,
                ),
            };
            TargetSetupField {
                value: if reduced { None } else { value },
                saved,
                field,
            }
        })
        .collect();
    Ok(Json(SetupFieldsResponse {
        target,
        difference: account
            .then(|| account_difference_line(&provider))
            .flatten()
            .map(str::to_string),
        provider,
        account,
        fields,
        reduced,
    }))
}

pub(super) fn routes() -> Router {
    Router::new().route("/config/setup_fields/{target}", get(get_setup_fields))
}
