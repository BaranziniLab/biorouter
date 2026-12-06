//! The Models page's routes: every chat provider, coding agent, decision model
//! and speech model with whether it is set up and its last check, and the
//! checks themselves. Reference: `docs/providers/model-setup.md`.
//!
//! - `GET /models/status`: the rows, from `biorouter::model_setup::status`.
//!   Never a value; a private row is reduced (`model_setup::reduce_for`) for a
//!   caller without private standing.
//! - `POST /models/checks`: start a check of the named targets, or of every row
//!   Check all offers. A check sends a saved key to its provider, so it asks the
//!   proof a live `/config/check_provider` asks (`provider_choice_proof`, which
//!   admits the person in a keyless `biorouter serve` page under SD-22), and a
//!   private target also needs private standing
//!   ([`HttpCaller::model_details_standing`]).
//! - `GET /models/checks/{id}`: a job's progress and results, reduced as the
//!   rows are.
//! - `POST /models/checks/{id}/cancel`: the same proof and standing as starting
//!   that check.
//!
//! A job the page starts names no chat, so `GET /active_work` lists it only to
//! a caller that may see private work, and `/active_work/{id}/cancel` stops it
//! only for such a caller; the page's own Stop calls the cancel route here.

use std::sync::Arc;

use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::routes::session_reach::{http_caller, HttpCaller};
use crate::state::AppState;
use biorouter::model_setup::checks::{self, CheckJobView};
use biorouter::model_setup::status::{self, ModelStatus};
use biorouter::model_setup::{reduce_for, reduce_job, CheckTarget, DetailStanding, KeyMap};
use biorouter::privacy::ProviderTier;
use biorouter_server::auth::is_provider_choice_proven;

/// The refusal for a caller without the proof. Plain text.
pub const CHECK_NEEDS_THE_PERSON: &str = "Checking a model sends its saved key to the \
provider, so only the person using Biorouter may start or stop one. Use Models in the \
Biorouter app, or run `biorouter models check` in a terminal on this computer.";

/// The refusal for a private target and a caller without private standing.
/// `{name}` and `{id}` are the row's display name and target id.
pub fn private_check_refusal(name: &str, id: &str) -> String {
    format!(
        "{name} is a private model, and this page may not check it. Check it from the \
         Biorouter app, or run `biorouter models check {id}` on the server."
    )
}

/// What `POST /models/checks` takes.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct StartChecksRequest {
    /// Target ids from `GET /models/status` (`chat/openai`, `agent/claude_code`,
    /// `decision/<provider>/<model>`, `speech/<model>`). A bare provider name
    /// is read as that chat provider.
    #[serde(default)]
    pub targets: Vec<String>,
    /// Check every row Check all offers: every set-up row it does not leave
    /// out. Without private standing, private rows are left out and named in
    /// `left_out`.
    #[serde(default)]
    pub all: bool,
}

/// A row Check all left out, and why.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LeftOut {
    pub id: String,
    pub reason: String,
}

/// What `POST /models/checks` answers.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StartChecksResponse {
    pub job: CheckJobView,
    /// Rows Check all left out for this caller.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOut>,
}

fn standing(caller: &HttpCaller) -> DetailStanding {
    if caller.model_details_standing() {
        DetailStanding::Private
    } else {
        DetailStanding::PublicOnly
    }
}

fn plain(status: StatusCode, text: impl Into<String>) -> Response {
    (status, text.into()).into_response()
}

/// The display name a refusal names a target by.
fn display_name(map: &KeyMap, target: &CheckTarget) -> String {
    map.providers()
        .iter()
        .find(|(metadata, _)| metadata.name == target.base_provider())
        .map(|(metadata, _)| metadata.display_name.clone())
        .unwrap_or_else(|| target.id())
}

/// The refusal when any of `targets` is private and the caller lacks standing.
fn private_target_refusal(
    map: &KeyMap,
    targets: &[CheckTarget],
    standing: DetailStanding,
) -> Option<Response> {
    if standing == DetailStanding::Private {
        return None;
    }
    let target = targets
        .iter()
        .find(|target| map.tier(target) == ProviderTier::Private)?;
    Some(plain(
        StatusCode::FORBIDDEN,
        private_check_refusal(&display_name(map, target), &target.id()),
    ))
}

#[utoipa::path(
    get,
    path = "/models/status",
    responses(
        (status = 200, description = "Every chat provider, coding agent, decision model and \
                                      speech model: whether it is set up, where its key goes and \
                                      its last check. Never a value. A private row is reduced \
                                      (address, model, step sentences and fix withheld) for a \
                                      caller without private standing", body = ModelStatus),
    ),
    tag = "Models"
)]
async fn models_status(headers: HeaderMap) -> Json<ModelStatus> {
    let standing = standing(&http_caller(&headers).await);
    let rows = status::rows()
        .await
        .into_iter()
        .map(|row| reduce_for(row, standing))
        .collect();
    Json(ModelStatus { rows })
}

#[utoipa::path(
    post,
    path = "/models/checks",
    request_body = StartChecksRequest,
    responses(
        (status = 200, description = "The check started; poll `GET /models/checks/{id}`", body = StartChecksResponse),
        (status = 400, description = "No target named, or an id that names no kind of target. Plain text"),
        (status = 403, description = "The request carried neither the user-action proof nor the \
                                      served person's (SD-22), or it named a private target and \
                                      the caller has no private standing. Plain text naming \
                                      where the check can run. Nothing was started"),
    ),
    tag = "Models"
)]
async fn start_checks(
    headers: HeaderMap,
    Json(request): Json<StartChecksRequest>,
) -> Result<Json<StartChecksResponse>, Response> {
    if !is_provider_choice_proven(&headers) {
        return Err(plain(StatusCode::FORBIDDEN, CHECK_NEEDS_THE_PERSON));
    }
    let standing = standing(&http_caller(&headers).await);
    let map = KeyMap::load().await;

    let mut targets = Vec::new();
    for id in &request.targets {
        match CheckTarget::parse(id) {
            Some(target) => targets.push(target),
            None => {
                return Err(plain(
                    StatusCode::BAD_REQUEST,
                    format!("`{id}` names no model. Use an id from GET /models/status."),
                ))
            }
        }
    }
    if let Some(refusal) = private_target_refusal(&map, &targets, standing) {
        return Err(refusal);
    }

    let mut left_out = Vec::new();
    if request.all {
        for target in status::check_all_targets(&status::rows().await) {
            if standing == DetailStanding::PublicOnly && map.tier(&target) == ProviderTier::Private
            {
                left_out.push(LeftOut {
                    id: target.id(),
                    reason: biorouter::model_setup::PRIVATE_NEEDS_STANDING.to_string(),
                });
                continue;
            }
            targets.push(target);
        }
    }
    if targets.is_empty() {
        return Err(plain(
            StatusCode::BAD_REQUEST,
            if request.all {
                "Nothing to check: no model is set up that this caller may check."
            } else {
                "Name a model to check, or ask for all of them."
            },
        ));
    }

    let jobs = checks::jobs();
    let id = jobs.start(targets, None);
    let job = jobs.view(&id).ok_or_else(|| {
        plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The check did not start.",
        )
    })?;
    Ok(Json(StartChecksResponse {
        job: reduce_job(job, standing, &map),
        left_out,
    }))
}

#[utoipa::path(
    get,
    path = "/models/checks/{id}",
    params(("id" = String, Path, description = "Job id from POST /models/checks")),
    responses(
        (status = 200, description = "The job's progress and results, private targets reduced \
                                      for a caller without private standing", body = CheckJobView),
        (status = 404, description = "No such job"),
    ),
    tag = "Models"
)]
async fn check_job(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<CheckJobView>, Response> {
    let view = checks::jobs()
        .view(&id)
        .ok_or_else(|| plain(StatusCode::NOT_FOUND, "No such check."))?;
    let standing = standing(&http_caller(&headers).await);
    let map = KeyMap::load().await;
    Ok(Json(reduce_job(view, standing, &map)))
}

#[utoipa::path(
    post,
    path = "/models/checks/{id}/cancel",
    params(("id" = String, Path, description = "Job id from POST /models/checks")),
    responses(
        (status = 200, description = "This job stopped waiting; a target no other job waits on \
                                      was stopped, and nothing it found is kept", body = CheckJobView),
        (status = 403, description = "The same refusal starting this check would get. Plain text. \
                                      Nothing was stopped"),
        (status = 404, description = "No such job"),
    ),
    tag = "Models"
)]
async fn cancel_check_job(
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<CheckJobView>, Response> {
    if !is_provider_choice_proven(&headers) {
        return Err(plain(StatusCode::FORBIDDEN, CHECK_NEEDS_THE_PERSON));
    }
    let jobs = checks::jobs();
    let info = jobs
        .info(&id)
        .ok_or_else(|| plain(StatusCode::NOT_FOUND, "No such check."))?;
    let standing = standing(&http_caller(&headers).await);
    let map = KeyMap::load().await;
    if let Some(refusal) = private_target_refusal(&map, &info.targets, standing) {
        return Err(refusal);
    }
    let view = jobs
        .cancel(&id)
        .ok_or_else(|| plain(StatusCode::NOT_FOUND, "No such check."))?;
    Ok(Json(reduce_job(view, standing, &map)))
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/models/status", get(models_status))
        .route("/models/checks", post(start_checks))
        .route("/models/checks/{id}", get(check_job))
        .route("/models/checks/{id}/cancel", post(cancel_check_job))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusals_name_where_a_check_can_run() {
        let text = private_check_refusal("Versa API Azure", "chat/versa_azure");
        assert!(text.contains("Biorouter app"));
        assert!(text.contains("`biorouter models check chat/versa_azure`"));
        assert!(CHECK_NEEDS_THE_PERSON.contains("biorouter models check"));
        for text in [text.as_str(), CHECK_NEEDS_THE_PERSON] {
            assert!(!text.contains('\u{2014}'), "no em dash: {text}");
        }
    }

    #[test]
    fn the_start_and_cancel_handlers_ask_the_proof_first() {
        let source = include_str!("models.rs");
        for function in ["async fn start_checks", "async fn cancel_check_job"] {
            let body = crate::routes::body_of(source, function);
            let proof = body
                .find("is_provider_choice_proven(")
                .unwrap_or_else(|| panic!("{function} does not ask the proof"));
            for later in [".start(", ".cancel("] {
                if let Some(at) = body.find(later) {
                    assert!(proof < at, "{function} acts before it asks the proof");
                }
            }
        }
    }
}
