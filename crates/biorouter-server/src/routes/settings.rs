//! The tool row's Undo (agent-settings design, "Undo and the journal").
//!
//! `POST /sessions/{session_id}/settings/changes/{change_id}/undo` reverts one change a chat
//! made through the settings capability. The person's click sends the desktop's user-action
//! proof, and that click is the approval: a direct or card-tier reverse applies with
//! [`PersonApproved`] and no card, a reverse that needs the computer's sign-in still raises
//! it, and a reverse only the person makes in Settings is refused with its place. The host
//! checks that the change id is in the journal and was made by the chat in the path, so an
//! Undo item forged into another tool's output posts an id that fails the check. On a keyless
//! served page, which cannot prove a person, only a direct reverse is accepted.
//!
//! After an Undo the route appends a note to the chat ("Undone: Approval mode is back to
//! Manual"), when no turn is running, so the model does not set it again.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use biorouter::catalog::CatalogEvents;
use biorouter::conversation::message::Message;
use biorouter::settings::host::{self, UndoBy};
use biorouter::settings::journal::is_change_id;
use biorouter::settings::standing::PersonApproved;
use biorouter_server::auth::{user_action_proof, UserActionProof};
use serde::Serialize;
use utoipa::ToSchema;

use super::usage_limit::{plain, reach_chat};
use crate::state::AppState;

/// Said when the id is not a change this daemon journaled.
pub const NO_SUCH_CHANGE: &str = "There is no settings change with that id.";
/// Said without the person's proof on a daemon that holds a key.
pub const UNDO_NEEDS_USER: &str =
    "Undo is the person's own click in the Biorouter app; nothing changed.";
/// Said when this daemon has no settings host.
pub const NO_HOST: &str = "Settings changes are not available here.";

/// What an Undo did.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUndoResponse {
    /// The line the chat shows: "Undone: Approval mode is back to Manual".
    pub note: String,
    /// The journal's id for the Undo itself.
    pub change_id: String,
    /// Whether the note was added to the chat (it is not while a turn runs).
    pub noted: bool,
}

/// Who is asking, from the request's proof: the person's click, a keyless page (direct
/// reverses only), or a caller refused outright.
fn undo_by(proof: UserActionProof, expected_key: bool) -> Result<UndoBy, &'static str> {
    match proof {
        // Minted only here, after the proof checked out for this request.
        UserActionProof::Proven => Ok(UndoBy::ToolRow(PersonApproved::from_proven_user_action())),
        UserActionProof::NoKeyInstalled if !expected_key => Ok(UndoBy::ToolRowWithoutProof),
        UserActionProof::NoKeyInstalled | UserActionProof::Unproven => Err(UNDO_NEEDS_USER),
    }
}

#[utoipa::path(
    post,
    path = "/sessions/{session_id}/settings/changes/{change_id}/undo",
    tag = "Settings",
    params(
        ("session_id" = String, Path, description = "The chat that made the change"),
        ("change_id" = String, Path, description = "The change to revert, as the tool row shows it")
    ),
    responses(
        (status = 200, description = "The change was reverted", body = SettingsUndoResponse),
        (status = 400, description = "Invalid session id (plain text)"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "Refused: the chat is out of reach, or the request does \
                                      not carry the person's proof (plain text)"),
        (status = 404, description = "No such chat, or no such change of this chat (plain text)"),
        (status = 409, description = "Not reverted: the setting moved since, the reverse needs \
                                      the person in Settings, or the approval was refused; the \
                                      body is the sentence that says why (plain text)"),
        (status = 503, description = "This daemon has no settings host (plain text)")
    ),
    security(("api_key" = []))
)]
pub async fn undo_setting_change(
    State(state): State<Arc<AppState>>,
    Path((session_id, change_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = reach_chat(&state, &session_id, &headers).await {
        return refusal;
    }
    if !is_change_id(&change_id) {
        return plain(StatusCode::NOT_FOUND, NO_SUCH_CHANGE);
    }
    let by = match undo_by(
        user_action_proof(&headers),
        biorouter_server::launch::expected_a_user_action_key(),
    ) {
        Ok(by) => by,
        Err(sentence) => return plain(StatusCode::FORBIDDEN, sentence),
    };
    let Some(settings) = host::get() else {
        return plain(StatusCode::SERVICE_UNAVAILABLE, NO_HOST);
    };
    let undone = match settings.undo(&session_id, &change_id, by, None).await {
        Ok(undone) => undone,
        Err(sentence) if sentence.starts_with("There is no settings change") => {
            return plain(StatusCode::NOT_FOUND, sentence)
        }
        Err(sentence) if sentence == "That change was made in another chat." => {
            return plain(StatusCode::NOT_FOUND, NO_SUCH_CHANGE)
        }
        Err(sentence) => return plain(StatusCode::CONFLICT, sentence),
    };
    // The note is the model's record that the person reverted it. A running turn owns the
    // conversation's tail, so the note waits for the person to see it in the response instead.
    let noted = !state.is_turn_active(&session_id)
        && state
            .session_manager()
            .add_message(&session_id, &Message::user().with_text(&undone.note))
            .await
            .is_ok();
    if noted {
        CatalogEvents::global().publish_session_refresh(&session_id);
    }
    Json(SettingsUndoResponse {
        note: undone.note,
        change_id: undone.entry.change_id,
        noted,
    })
    .into_response()
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/sessions/{session_id}/settings/changes/{change_id}/undo",
            post(undo_setting_change),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the person's proof mints a standing; a keyless page may make a direct reverse;
    /// a daemon that expected a key and holds none refuses like one that holds it.
    #[test]
    fn the_proof_decides_who_is_undoing() {
        assert!(matches!(
            undo_by(UserActionProof::Proven, true),
            Ok(UndoBy::ToolRow(_))
        ));
        assert_eq!(
            undo_by(UserActionProof::NoKeyInstalled, false),
            Ok(UndoBy::ToolRowWithoutProof)
        );
        assert_eq!(
            undo_by(UserActionProof::NoKeyInstalled, true),
            Err(UNDO_NEEDS_USER)
        );
        assert_eq!(
            undo_by(UserActionProof::Unproven, true),
            Err(UNDO_NEEDS_USER)
        );
        assert_eq!(
            undo_by(UserActionProof::Unproven, false),
            Err(UNDO_NEEDS_USER)
        );
    }
}
