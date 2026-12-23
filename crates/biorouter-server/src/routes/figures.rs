//! The looks a person picks under a figure: `POST /sessions/{session_id}/figures/{figure_id}/look`.
//!
//! The chips under a figure (Larger text, Fewer labels, Other colors) redraw it on the page at once. This keeps
//! the choice with the chat, so it is still there when the chat is opened again, and so the model is told of it
//! ([`biorouter::agents::figure_looks`]).
//!
//! The gate is [`session_reach`](crate::routes::session_reach::session_reach), then the person's proof: the
//! chat's model is told "the person chose", so nothing else may write it. On a `biorouter serve` daemon, which
//! holds no key, the person in the served page counts (SD-25). The answer is the same whether or not the chat
//! has a figure of that id, because a figure of the running turn is not stored yet.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use biorouter::agents::figure_looks::{self, QuickLook};
use biorouter_server::auth::{served_person_present, user_action_proof, UserActionProof};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::usage_limit::{plain, reach_chat};
use crate::state::AppState;

pub const LOOK_NEEDS_USER: &str = "The looks under a figure are the user's to choose, and this request carried \
     no proof that it came from them. Nothing was changed. To change a figure yourself, call render_figure with \
     its id and a look.";
pub const NOT_A_FIGURE: &str =
    "That is not a figure id: it must be 1 to 40 lower case letters, digits or hyphens.";
pub const NOT_A_LOOK: &str =
    "Send {\"quick\": [...]} with any of larger, fewer and other, or none of them for the figure as it was made.";

/// Everything the person has chosen for one figure. An empty list is the figure as it was made.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FigureLookRequest {
    pub quick: Vec<QuickLook>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FigureLookResponse {
    /// What is kept for the figure, each look once.
    pub quick: Vec<QuickLook>,
}

/// The ids the figure server gives out and accepts.
fn is_figure_id(id: &str) -> bool {
    let own = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    id.len() <= 40
        && id.bytes().next().is_some_and(own)
        && id.bytes().all(|byte| own(byte) || byte == b'-')
}

/// Whether the person is asking: their proof, or on a daemon that was never meant to hold a key, the person in
/// the page it serves. A desktop daemon whose key did not arrive gains nothing.
fn the_person_asks(headers: &HeaderMap, expected_key: bool) -> bool {
    match user_action_proof(headers) {
        UserActionProof::Proven => true,
        UserActionProof::NoKeyInstalled => !expected_key && served_person_present(headers),
        UserActionProof::Unproven => false,
    }
}

#[utoipa::path(
    post,
    path = "/sessions/{session_id}/figures/{figure_id}/look",
    tag = "Session Management",
    params(
        ("session_id" = String, Path, description = "The chat the figure is in"),
        ("figure_id" = String, Path, description = "The figure, by the id its result gives it")
    ),
    request_body = FigureLookRequest,
    responses(
        (status = 200, description = "What is kept for the figure", body = FigureLookResponse),
        (status = 400, description = "An invalid session id, figure id or body (plain text)"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "Refused: the chat is out of reach, or the request does not carry the \
                                      person's proof (plain text)"),
        (status = 404, description = "Session not found (plain text)"),
        (status = 500, description = "Internal server error")
    ),
    security(("api_key" = []))
)]
pub async fn set_figure_look(
    State(state): State<Arc<AppState>>,
    Path((session_id, figure_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = reach_chat(&state, &session_id, &headers).await {
        return refusal;
    }
    let expected_key = biorouter_server::launch::expected_a_user_action_key();
    if !the_person_asks(&headers, expected_key) {
        return plain(StatusCode::FORBIDDEN, LOOK_NEEDS_USER);
    }
    if !is_figure_id(&figure_id) {
        return plain(StatusCode::BAD_REQUEST, NOT_A_FIGURE);
    }
    let Ok(FigureLookRequest { quick }) = serde_json::from_slice(&body) else {
        return plain(StatusCode::BAD_REQUEST, NOT_A_LOOK);
    };
    match figure_looks::set(state.session_manager(), &session_id, &figure_id, quick).await {
        Ok(Some(quick)) => Json(FigureLookResponse { quick }).into_response(),
        Ok(None) => plain(StatusCode::NOT_FOUND, "There is no chat with that id."),
        Err(error) => {
            tracing::error!(
                "could not keep a figure's look: {}",
                biorouter::logging::error_kind(&error)
            );
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/sessions/{session_id}/figures/{figure_id}/look",
            post(set_figure_look),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_id_the_figure_server_gives_out_is_one() {
        for id in ["fig-7k2m9q", "a", "2", &"a".repeat(40)] {
            assert!(is_figure_id(id), "{id}");
        }
        for id in ["", "-a", "Fig", "a b", "a\"b", "å", &"a".repeat(41)] {
            assert!(!is_figure_id(id), "{id}");
        }
    }
}
