use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use biorouter::context_mgmt::{
    auto_compact_max_tokens, chat_auto_compact_threshold, default_auto_compact_threshold,
    set_chat_auto_compact_threshold,
};
use biorouter::session::{Session, SessionType};
use biorouter_server::auth::{user_action_proof, UserActionProof};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::session_reach::{expected_session_incarnation, http_caller, session_reach};
use super::usage_limit::{plain, reach_chat};
use crate::state::AppState;

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCompactionResponse {
    threshold: Option<f64>,
    default_threshold: f64,
    max_tokens: Option<usize>,
    incarnation: String,
    editable: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSessionCompactionRequest {
    /// Null inherits the Settings default. Zero disables automatic compaction.
    #[schema(value_type = Option<f64>, required = true)]
    threshold: serde_json::Value,
}

fn reading(
    session: &Session,
    incarnation: i64,
    threshold: Option<f64>,
    proof: UserActionProof,
) -> Response {
    Json(SessionCompactionResponse {
        threshold,
        default_threshold: default_auto_compact_threshold(),
        max_tokens: auto_compact_max_tokens(),
        incarnation: incarnation.to_string(),
        editable: write_proof_refusal(proof).is_none()
            && session.session_type != SessionType::SubAgent,
    })
    .into_response()
}

fn write_proof_refusal(proof: UserActionProof) -> Option<&'static str> {
    match proof {
        UserActionProof::Proven => None,
        UserActionProof::Unproven => {
            Some("Changing auto-compaction requires proof that the request came from the user.")
        }
        UserActionProof::NoKeyInstalled => Some(
            "This daemon cannot verify a user action. Change auto-compaction in the Biorouter app.",
        ),
    }
}

fn changed_chat() -> Response {
    plain(
        StatusCode::CONFLICT,
        "The chat changed. Reopen the context card.",
    )
}

#[utoipa::path(
    get,
    path = "/sessions/{session_id}/compaction",
    tag = "Session",
    params(("session_id" = String, Path, description = "Chat id")),
    responses(
        (status = 200, description = "The chat's auto-compaction preference", body = SessionCompactionResponse),
        (status = 400, description = "Invalid chat id"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "Chat out of reach"),
        (status = 404, description = "Chat missing"),
        (status = 409, description = "Chat changed"),
        (status = 500, description = "Internal server error")
    ),
    security(("api_key" = []))
)]
pub async fn get_session_compaction(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !super::session::is_valid_session_id(&session_id) {
        return plain(StatusCode::BAD_REQUEST, "That is not a chat id.");
    }
    let manager = state.session_manager();
    if let Err(refusal) = session_reach(manager, &session_id, &headers).await {
        return refusal.into_response();
    }
    let incarnation = match manager.session_incarnation(&session_id).await {
        Ok(Some(incarnation)) => incarnation,
        Ok(None) => return plain(StatusCode::NOT_FOUND, "There is no chat with that id."),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    // The first gate precedes the identity lookup. Authorize again now that
    // the snapshot below can bind that decision to one incarnation.
    if let Err(refusal) = session_reach(manager, &session_id, &headers).await {
        return refusal.into_response();
    }
    let caller = http_caller(&headers).await;
    match manager
        .session_for_history(&session_id, incarnation, false, |row| {
            caller.reaches_stored_session(row.privacy_tier)
        })
        .await
    {
        Ok(Some(session)) => reading(
            &session,
            incarnation,
            chat_auto_compact_threshold(&session),
            user_action_proof(&headers),
        ),
        Ok(None) => changed_chat(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[utoipa::path(
    put,
    path = "/sessions/{session_id}/compaction",
    tag = "Session",
    params(
        ("session_id" = String, Path, description = "Chat id"),
        ("X-Biorouter-Session-Incarnation" = String, Header, description = "Identity returned by GET")
    ),
    request_body = SetSessionCompactionRequest,
    responses(
        (status = 200, description = "The saved preference", body = SessionCompactionResponse),
        (status = 400, description = "Invalid request"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "Chat out of reach or no user proof"),
        (status = 404, description = "Chat missing"),
        (status = 409, description = "Chat changed"),
        (status = 500, description = "Internal server error")
    ),
    security(("api_key" = []))
)]
pub async fn put_session_compaction(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let session = match reach_chat(&state, &session_id, &headers).await {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let proof = user_action_proof(&headers);
    if let Some(message) = write_proof_refusal(proof) {
        return plain(StatusCode::FORBIDDEN, message);
    }
    if session.session_type == SessionType::SubAgent {
        return plain(
            StatusCode::BAD_REQUEST,
            "Auto-compaction cannot be set on a subagent's chat.",
        );
    }
    let incarnation = match expected_session_incarnation(&headers) {
        Ok(Some(incarnation)) => incarnation,
        Ok(None) => return plain(StatusCode::BAD_REQUEST, "A chat identity is required."),
        Err(refusal) => return refusal.into_response(),
    };
    let threshold = match serde_json::from_slice::<SetSessionCompactionRequest>(&body) {
        Ok(request) if request.threshold.is_null() => None,
        Ok(request) => match request.threshold.as_f64() {
            Some(value) if (0.0..1.0).contains(&value) => Some(value),
            _ => {
                return plain(
                    StatusCode::BAD_REQUEST,
                    "The threshold must be from 0 up to, but below, 1.",
                )
            }
        },
        Err(_) => return plain(StatusCode::BAD_REQUEST, "The threshold could not be read."),
    };
    match set_chat_auto_compact_threshold(
        state.session_manager(),
        &session_id,
        incarnation,
        threshold,
    )
    .await
    {
        Ok(true) => reading(&session, incarnation, threshold, proof),
        Ok(false) => changed_chat(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/sessions/{session_id}/compaction",
            get(get_session_compaction).put(put_session_compaction),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_writes_require_proof_even_on_a_keyless_daemon() {
        assert!(write_proof_refusal(UserActionProof::NoKeyInstalled).is_some());
        assert!(write_proof_refusal(UserActionProof::Unproven).is_some());
        assert!(write_proof_refusal(UserActionProof::Proven).is_none());
    }
}
