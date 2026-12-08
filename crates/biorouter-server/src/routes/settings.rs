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
//!
//! `PUT /settings/client-state` is how a window answers the settings the daemon delivered to
//! it (S4, [`WindowChannel`]): what it applied, what it skipped and why, and a snapshot of its
//! window-owned and main-owned values. It asks the person's proof (on a keyless `biorouter
//! serve`, the person in the served page: SD-23), so a caller holding only the secret, such as
//! a public chat's shell, can neither answer a change nor change what a chat reads back. An
//! answer to a chat-scoped change also asks that chat's reach, the gate every chat-naming route
//! asks; an answer refused there is dropped and the rest of the report lands.

use std::sync::Arc;

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{post, put};
use axum::{Json, Router};
use biorouter::catalog::CatalogEvents;
use biorouter::conversation::message::Message;
use biorouter::settings::host::{self, UndoBy};
use biorouter::settings::journal::is_change_id;
use biorouter::settings::standing::PersonApproved;
use biorouter::settings::window::{self, ClientState, ClientSurface, WindowChannel};
use biorouter_server::auth::{served_person_present, user_action_proof, UserActionProof};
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
/// Said to a window report without the person's proof.
pub const REPORT_NEEDS_USER: &str =
    "Only a Biorouter window, with the person's proof, reports its settings; nothing changed.";
/// Said to a body that is not a window report (an unknown field, a chat id, a wrong shape).
pub const NOT_A_REPORT: &str = "That is not a window's settings report.";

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

/// How a window report is admitted: the person's proof, or on a keyless `biorouter serve`
/// whose launcher promised no key, the person in the served page (SD-23), whose report then
/// speaks for a browser page whatever surface it names. `None` refuses it. A desktop daemon
/// whose key did not arrive gains nothing.
fn report_surface(headers: &HeaderMap, expected_key: bool) -> Option<Option<ClientSurface>> {
    match user_action_proof(headers) {
        UserActionProof::Proven => Some(None),
        UserActionProof::NoKeyInstalled if !expected_key && served_person_present(headers) => {
            Some(Some(ClientSurface::Served))
        }
        UserActionProof::NoKeyInstalled | UserActionProof::Unproven => None,
    }
}

/// Keep the answers of `report` whose chat-scoped change this caller reaches; an answer to a
/// change that is not chat-scoped, or no longer waits, passes untouched (the channel ignores
/// one it does not wait on). Returns the change ids whose answers were dropped, so the channel
/// stops waiting on this window for them.
async fn within_reach(
    state: &AppState,
    windows: &WindowChannel,
    headers: &HeaderMap,
    report: &mut ClientState,
) -> Vec<String> {
    let mut reached: HashMap<String, bool> = HashMap::new();
    let mut dropped = Vec::new();
    let mut applied = Vec::with_capacity(report.applied.len());
    for answer in std::mem::take(&mut report.applied) {
        if reaches(state, windows, headers, &mut reached, &answer.change_id).await {
            applied.push(answer);
        } else {
            dropped.push(answer.change_id);
        }
    }
    let mut skipped = Vec::with_capacity(report.skipped.len());
    for answer in std::mem::take(&mut report.skipped) {
        if reaches(state, windows, headers, &mut reached, &answer.change_id).await {
            skipped.push(answer);
        } else {
            dropped.push(answer.change_id);
        }
    }
    report.applied = applied;
    report.skipped = skipped;
    dropped
}

/// Whether the caller reaches the chat `change_id` was issued for (asked once per chat), or
/// the change is not chat-scoped.
async fn reaches(
    state: &AppState,
    windows: &WindowChannel,
    headers: &HeaderMap,
    reached: &mut HashMap<String, bool>,
    change_id: &str,
) -> bool {
    let Some(chat) = windows.chat_of(change_id) else {
        return true;
    };
    if let Some(known) = reached.get(&chat) {
        return *known;
    }
    let ok = reach_chat(state, &chat, headers).await.is_ok();
    reached.insert(chat, ok);
    ok
}

#[utoipa::path(
    put,
    path = "/settings/client-state",
    tag = "Settings",
    request_body = ClientState,
    responses(
        (status = 204, description = "The report was taken (an answer refused by a chat's \
                                      reach, or for a change no longer waiting, counts for \
                                      nothing)"),
        (status = 400, description = "Not a window report, or a snapshot naming a setting a \
                                      window may not report (plain text)"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "Refused: the request does not carry the person's proof \
                                      (plain text)"),
        (status = 503, description = "This daemon has no window channel (plain text)")
    ),
    security(("api_key" = []))
)]
pub async fn put_client_state(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(surface) = report_surface(
        &headers,
        biorouter_server::launch::expected_a_user_action_key(),
    ) else {
        return plain(StatusCode::FORBIDDEN, REPORT_NEEDS_USER);
    };
    let Ok(mut report) = serde_json::from_slice::<ClientState>(&body) else {
        return plain(StatusCode::BAD_REQUEST, NOT_A_REPORT);
    };
    if let Some(surface) = surface {
        report.surface = surface;
    }
    if let Err(sentence) = window::check_report(&report) {
        return plain(StatusCode::BAD_REQUEST, sentence);
    }
    let Some(settings) = host::get() else {
        return plain(StatusCode::SERVICE_UNAVAILABLE, NO_HOST);
    };
    let Some(windows) = settings.windows() else {
        return plain(StatusCode::SERVICE_UNAVAILABLE, NO_HOST);
    };
    let dropped = within_reach(&state, windows, &headers, &mut report).await;
    match windows.accept_excusing(report, &dropped) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(sentence) => plain(StatusCode::BAD_REQUEST, sentence),
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/sessions/{session_id}/settings/changes/{change_id}/undo",
            post(undo_setting_change),
        )
        .route("/settings/client-state", put(put_client_state))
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
