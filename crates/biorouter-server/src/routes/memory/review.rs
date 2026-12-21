use super::{
    get, post, AppState, Arc, Deserialize, IntoParams, Json, Query, Router, Serialize, State,
    StatusCode, ToSchema,
};
use axum::{
    extract::{DefaultBodyLimit, Request},
    http::{header, HeaderValue},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use biorouter::memory::{
    actions::{approve, dismiss, revoke, source_current},
    review::DraftState,
    Scope,
};

const PAGE_SIZE: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReviewScope {
    Project,
    User,
}

impl From<&Scope> for ReviewScope {
    fn from(scope: &Scope) -> Self {
        match scope {
            Scope::Project(_) => Self::Project,
            Scope::User => Self::User,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fact: Option<String>,
    scope: ReviewScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    classification: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    institution: Option<String>,
    state: String,
    destination: String,
}

impl ReviewScope {
    fn destination(self) -> &'static str {
        match self {
            Self::Project => "Project Knowledge",
            Self::User => "Approved preferences",
        }
    }
}

impl ReviewDraft {
    fn redacted(id: String, scope: ReviewScope) -> Self {
        Self {
            id,
            source_id: None,
            fact: None,
            scope,
            project_directory: None,
            classification: None,
            institution: None,
            state: "accepted".to_owned(),
            destination: scope.destination().to_owned(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewPage {
    drafts: Vec<ReviewDraft>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ReviewQuery {
    after: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewApproval {
    id: String,
    scope: ReviewScope,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewSelection {
    id: String,
}

async fn require_person(request: Request, next: Next) -> Response {
    let mut response = if biorouter_server::auth::is_user_action(request.headers()) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/memory/review", get(list_review))
        .route("/memory/review/approve", post(approve_review))
        .route("/memory/review/dismiss", post(dismiss_review))
        .route("/memory/review/revoke", post(revoke_review))
        .layer(DefaultBodyLimit::max(2048))
        .route_layer(middleware::from_fn(require_person))
        .with_state(state)
}

#[utoipa::path(
    get, path = "/memory/review", params(ReviewQuery),
    responses((status = 200, body = ReviewPage), (status = 401, description = "Daemon authentication required"), (status = 403, description = "Person authorization required")),
    security(("api_key" = [], "user_action" = [])),
    tag = "Memory"
)]
pub async fn list_review(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ReviewQuery>,
) -> Result<Json<ReviewPage>, StatusCode> {
    if query.after.as_ref().is_some_and(|id| id.len() > 256) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let manager = state.session_manager();
    let mut rows = manager
        .memory_drafts(query.after.as_deref(), PAGE_SIZE + 1)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let next_cursor = if rows.len() > PAGE_SIZE as usize {
        rows.truncate(PAGE_SIZE as usize);
        rows.last().map(|draft| draft.id.clone())
    } else {
        None
    };
    let mut drafts = Vec::new();
    for draft in rows {
        let review_state = match draft.state {
            DraftState::Pending => "pending",
            DraftState::Accepted | DraftState::Revoking => "accepted",
            _ => continue,
        };
        let scope = ReviewScope::from(&draft.scope);
        let project_directory = match &draft.scope {
            Scope::Project(path) => path.to_str().map(str::to_owned),
            Scope::User => None,
        };
        if !source_current(manager, &draft).await.unwrap_or(false)
            || (scope == ReviewScope::Project && project_directory.is_none())
        {
            if matches!(draft.state, DraftState::Accepted | DraftState::Revoking) {
                drafts.push(ReviewDraft::redacted(draft.id, scope));
            }
            continue;
        }
        drafts.push(ReviewDraft {
            id: draft.id,
            source_id: Some(draft.source_id),
            fact: Some(draft.fact),
            scope,
            project_directory,
            classification: Some(draft.classification.as_sql().to_owned()),
            institution: draft.institution.map(|id| id.to_string()),
            state: review_state.to_owned(),
            destination: scope.destination().to_owned(),
        });
    }
    Ok(Json(ReviewPage {
        drafts,
        next_cursor,
    }))
}

#[utoipa::path(
    post, path = "/memory/review/approve", request_body = ReviewApproval,
    responses((status = 204, description = "Review updated"), (status = 401, description = "Daemon authentication required"), (status = 403, description = "Person authorization required"), (status = 409, description = "Review is no longer current")),
    security(("api_key" = [], "user_action" = [])),
    tag = "Memory"
)]
pub async fn approve_review(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ReviewApproval>,
) -> Result<StatusCode, StatusCode> {
    let manager = state.session_manager();
    let draft = manager
        .memory_draft(&request.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter(|draft| ReviewScope::from(&draft.scope) == request.scope)
        .ok_or(StatusCode::CONFLICT)?;
    action_status(approve(manager, &request.id, &draft.scope).await)
}

#[utoipa::path(
    post, path = "/memory/review/dismiss", request_body = ReviewSelection,
    responses((status = 204, description = "Review updated"), (status = 401, description = "Daemon authentication required"), (status = 403, description = "Person authorization required"), (status = 409, description = "Review is no longer current")),
    security(("api_key" = [], "user_action" = [])),
    tag = "Memory"
)]
pub async fn dismiss_review(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ReviewSelection>,
) -> Result<StatusCode, StatusCode> {
    let manager = state.session_manager();
    action_status(dismiss(manager, &request.id).await)
}

#[utoipa::path(
    post, path = "/memory/review/revoke", request_body = ReviewSelection,
    responses((status = 204, description = "Review updated"), (status = 401, description = "Daemon authentication required"), (status = 403, description = "Person authorization required"), (status = 409, description = "Review is no longer current")),
    security(("api_key" = [], "user_action" = [])),
    tag = "Memory"
)]
pub async fn revoke_review(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ReviewSelection>,
) -> Result<StatusCode, StatusCode> {
    let manager = state.session_manager();
    action_status(revoke(manager, &request.id).await)
}

fn action_status(result: anyhow::Result<bool>) -> Result<StatusCode, StatusCode> {
    match result {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(StatusCode::CONFLICT),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inaccessible_approved_memory_can_be_revoked_without_exposing_source_details() {
        let row = serde_json::to_value(ReviewDraft::redacted(
            "review-id".into(),
            ReviewScope::Project,
        ))
        .unwrap();
        assert_eq!(
            row,
            serde_json::json!({
                "id": "review-id",
                "scope": "project",
                "state": "accepted",
                "destination": "Project Knowledge"
            })
        );
    }
}
