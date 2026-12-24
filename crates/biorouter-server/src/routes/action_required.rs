use crate::state::AppState;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use biorouter::action_required_manager::ElicitationOutcome;
use biorouter::agents::approval_relay::{self, ResolveOutcome};
use biorouter::agents::ConfirmationOutcome;
use biorouter::extension_install::{cancel_credentials, submit_any_credentials, SubmitOutcome};
use biorouter::permission::permission_confirmation::PrincipalType;
use biorouter::permission::{Permission, PermissionConfirmation};
use biorouter_server::auth::{user_action_proof, UserActionProof};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmToolActionRequest {
    id: String,
    #[serde(default = "default_principal_type")]
    principal_type: PrincipalType,
    action: String,
    session_id: String,
}

fn default_principal_type() -> PrincipalType {
    PrincipalType::Tool
}

/// Infrastructure failures have no user-facing explanation, unlike proof refusals.
fn status_only(status: StatusCode) -> (StatusCode, Json<Value>) {
    (status, Json(serde_json::json!({})))
}

async fn confirmation_authority(
    state: &AppState,
    headers: &HeaderMap,
    request: &ConfirmToolActionRequest,
) -> Result<(bool, biorouter::pending_user_action::DecisionAuthority), (StatusCode, Json<Value>)> {
    // ⚠ The two refusals say different things, and returning a bare 403 for
    // both is what made this card unanswerable-and-unexplained in browser mode.
    // A caller who presented no proof is being told "the user decides this"; a
    // caller on a daemon that holds no key is being told "this control is
    // unavailable here" — and sending the second person hunting for a
    // permission they can never obtain is the failure `UserActionProof` draws
    // three variants for.
    // ⚠ Sampled ONCE, unconditionally, before the check below. Two reads of
    // the header would leave a window between `requires_user_proof_in_session`
    // (one lock acquisition) and `resolve_in_session` (a later one) — and a
    // gate whose two halves can observe different instants is the race the
    // sample-once rule exists to close.
    let folder_request = biorouter::pending_user_action::PendingUserActions::global()
        .requires_user_proof_in_session(&request.session_id, &request.id)
        && matches!(
            biorouter::pending_user_action::PendingUserActions::global().peek(&request.id),
            Some(biorouter::pending_user_action::UserActionRequest::FolderAccess(_))
        );
    if folder_request {
        super::session_reach::session_reach(state.session_manager(), &request.session_id, headers)
            .await
            .map_err(|error| status_only(error.status))?;
    }
    let folder_decline = folder_request && matches!(request.action.as_str(), "deny" | "cancel");
    let proof = if folder_decline {
        UserActionProof::Unproven
    } else if folder_request {
        biorouter_server::auth::folder_access_action_proof(headers)
    } else {
        user_action_proof(headers)
    };
    if folder_request
        && !folder_decline
        && proof != UserActionProof::Proven
        && biorouter_server::auth::folder_access_action_locked_out()
    {
        return Err(status_only(StatusCode::TOO_MANY_REQUESTS));
    }
    let authority = match proof {
        UserActionProof::Proven if folder_request => {
            match biorouter_server::native_client::from_headers(headers).map_err(status_only)? {
                Some(client) => biorouter::pending_user_action::DecisionAuthority::from_native_folder_access_proof(&client),
                None => biorouter::pending_user_action::DecisionAuthority::from_folder_access_proof(),
            }
        }
        UserActionProof::Proven => {
            biorouter::pending_user_action::DecisionAuthority::from_user_action_proof()
        }
        _ => biorouter::pending_user_action::DecisionAuthority::unproven(),
    };
    if biorouter::pending_user_action::PendingUserActions::global()
        .requires_user_proof_in_session(&request.session_id, &request.id)
        && proof != UserActionProof::Proven
        && !folder_decline
    {
        let no_key = proof == UserActionProof::NoKeyInstalled;
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "status": "refused",
                "reason": if no_key { "noKeyInstalled" } else { "unproven" },
                "error": if folder_request && no_key {
                    "Folder approval is not configured. Start the browser server with biorouter serve --folder-access-approval, then retry this file operation and enter the separate approval key."
                } else if folder_request {
                    "Enter the separate folder approval key configured at server startup. The pending operation has not been approved."
                } else if no_key { NO_KEY_APPROVAL_REFUSAL } else { UNPROVEN_APPROVAL_REFUSAL }
            })),
        ));
    }
    Ok((folder_request, authority))
}

#[utoipa::path(
    post,
    path = "/action-required/tool-confirmation",
    request_body = ConfirmToolActionRequest,
    responses(
        (status = 200, description = "Decision processed; `status` is `delivered` or `unknown`", body = Value),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 403, description = "Refused: `reason` is `unproven` (this request carried no proof it came from the user) or `noKeyInstalled` (this daemon can never obtain that proof)", body = Value),
        (status = 500, description = "Internal server error")
    )
)]
pub async fn confirm_tool_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ConfirmToolActionRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    // BR-62: the opaque card ID identifies one prompt, including when it is
    // mirrored. A replay after retirement returns unknown. The provider's
    // tool call ID is reserved for pairing messages in the transcript.
    let (folder_request, authority) =
        confirmation_authority(state.as_ref(), &headers, &request).await?;
    if request.action == "allow_session" && !folder_request {
        super::session_reach::session_reach(state.session_manager(), &request.session_id, &headers)
            .await
            .map_err(|error| status_only(error.status))?;
        let agent = state.peek_agent(&request.session_id).await;
        let status = match agent {
            Some(agent) => match agent
                .approve_tool_for_session(
                    &request.session_id,
                    &request.id,
                    request.principal_type,
                    authority,
                )
                .await
            {
                ConfirmationOutcome::Delivered => "delivered",
                ConfirmationOutcome::Unknown => "unknown",
                ConfirmationOutcome::Unproven => "refused",
            },
            None => "unknown",
        };
        return Ok(Json(serde_json::json!({ "status": status })));
    }
    let permission = match request.action.as_str() {
        "allow_session"
            if matches!(
                biorouter::pending_user_action::PendingUserActions::global().peek(&request.id),
                Some(biorouter::pending_user_action::UserActionRequest::FolderAccess(_))
            ) =>
        {
            Permission::AlwaysAllow
        }
        "cancel" if folder_request => Permission::Cancel,
        "always_allow" => Permission::AlwaysAllow,
        "allow_once" => Permission::AllowOnce,
        "deny" => Permission::DenyOnce,
        // An answer this door does not know refuses the call, and is no person's no.
        _ => Permission::DenyUnanswered,
    };

    // BR-71 Task 36b: two surfaces, ONE pending ask. The escalation card in the
    // parent's chat carries the origin's approval card id, so a decision posted
    // from either session resolves the same relay entry — and the OTHER surface
    // is dismissed rather than left pending.
    if let Some(route) = approval_relay::lookup_route(&request.id, &request.session_id) {
        // Keep the fallible agent lookup ahead of the first-writer decision.
        // Both resolve and delivery stay bound to the original registration.
        let ask = route.origin();
        let origin = state
            .get_agent_for_route(ask.session_id.clone())
            .await
            .map_err(status_only)?;
        return match route.resolve(permission, &request.session_id) {
            ResolveOutcome::Resolved { decision, notify } => {
                let outcome = route
                    .deliver(
                        &origin,
                        PermissionConfirmation {
                            principal_type: request.principal_type,
                            permission: decision,
                        },
                        authority,
                    )
                    .await;
                dismiss_on(&notify, &ask.request_id).await;
                Ok(Json(serde_json::json!({
                    "status": match outcome {
                        ConfirmationOutcome::Delivered => "delivered",
                        ConfirmationOutcome::Unknown => "unknown",
                        ConfirmationOutcome::Unproven => "refused",
                    },
                    "dismissed": notify,
                })))
            }
            // The other surface got there first. 200 and the truth: a
            // double-click is a no-op, and the client reconciles its card from
            // the decision rather than re-posting.
            ResolveOutcome::AlreadyResolved(decision) => Ok(Json(serde_json::json!({
                "status": "already_resolved",
                "decision": decision,
            }))),
            ResolveOutcome::Unknown => Ok(Json(serde_json::json!({ "status": "unknown" }))),
        };
    }

    // Not a delegated ask: the pre-Task-36b path, unchanged.
    let posted_session_id = request.session_id;
    let agent = state
        .get_agent_for_route(posted_session_id.clone())
        .await
        .map_err(status_only)?;
    let outcome = agent
        .handle_confirmation_for_session(
            &posted_session_id,
            request.id.clone(),
            PermissionConfirmation {
                principal_type: request.principal_type,
                permission,
            },
            authority,
        )
        .await;

    let status = match outcome {
        ConfirmationOutcome::Delivered => "delivered",
        ConfirmationOutcome::Unknown => "unknown",
        ConfirmationOutcome::Unproven => "refused",
    };

    Ok(Json(serde_json::json!({ "status": status })))
}

/// A-5: tell every other surface the ask is answered, so its card stops showing
/// as pending. Best-effort — the relay is the truth, and a client that misses
/// the frame learns on its next POST (`already_resolved`).
///
/// ⚠ **The renderer does not handle `resolve_confirmation` yet.** The desktop
/// command union (`workspaceCommandRegistry.ts`) covers `open_tab` /
/// `activate_tab` / `close_tab` / `open_window` / `notify` / `annotate_tab`, so
/// today this frame is dropped and the second card keeps *rendering* as pending
/// until the user clicks it, at which point the `already_resolved` response
/// reconciles it. The wire contract below is the finished half; adding the
/// `resolve_confirmation` case to that registry is Task 25/37's, and until it
/// lands "approve once, both cards clear on their own" is only true for the
/// surface that was clicked. Nothing here needs to change when it does.
async fn dismiss_on(session_ids: &[String], request_id: &str) {
    let Some(services) = biorouter::workspace_services::get() else {
        return;
    };
    if !services.gui_attached() {
        return;
    }
    for session_id in session_ids {
        let _ = services
            .gui_command(
                serde_json::json!({
                    "type": "workspace",
                    "cmd": "resolve_confirmation",
                    "session_id": session_id,
                    "request_id": request_id,
                }),
                false,
            )
            .await;
    }
}

/// Answering a credential card (#117).
///
/// ⚠ **This request body carries secrets and nothing else in the codebase does.**
/// The values reach `submit_credentials`, which writes them to the OS credential
/// store and drops them. Do not add a field to the response that could carry one
/// back, do not add `#[derive(Debug)]` (see the hand-written impl below), and do
/// not log the body.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitSecretsRequest {
    /// The card id, as published on the `secretRequest` message.
    id: String,
    /// What the user typed, keyed by the card's key names.
    #[serde(default)]
    values: HashMap<String, String>,
    /// The user dismissed the dialog. `values` is ignored when this is set.
    #[serde(default)]
    cancelled: bool,
    /// A provider card only: the person pressed **Save anyway** after the provider's
    /// address could not be reached, so the values are saved without the candidate check.
    /// A provider that answered and refused the key is never saved anyway.
    #[serde(default)]
    save_anyway: bool,
}

/// Redacting, deliberately.
///
/// `Debug` is derived on every other request type here, and a derive on this one
/// would put a passcode into any `tracing` line, panic message or test failure
/// that happened to format the request. Naming the *keys* keeps the type
/// debuggable without that ever being possible.
impl std::fmt::Debug for SubmitSecretsRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&str> = self.values.keys().map(String::as_str).collect();
        keys.sort_unstable();
        f.debug_struct("SubmitSecretsRequest")
            .field("id", &self.id)
            .field("keys", &keys)
            .field("cancelled", &self.cancelled)
            .field("save_anyway", &self.save_anyway)
            .finish()
    }
}

/// Store the credentials an extension install is parked on, and release it.
///
/// The response reports **names only**: `configuredKeys` on success, `missing`
/// when a required field came back empty. There is nowhere in it a value can
/// sit, which is what lets the parked install — and therefore the model — be
/// told the truth about what happened without being told what it was.
///
/// Requires the DR-16 proof-of-user header. The model reaches this daemon over
/// the same HTTP with the same secret key, so without the proof it could satisfy
/// its own credential card with a value it invented and drive the install past
/// the one step that exists to involve a person.
#[utoipa::path(
    post,
    path = "/action-required/secrets",
    request_body = SubmitSecretsRequest,
    responses(
        (status = 200, description = "Names of the keys configured, which required ones are still missing, or, for a provider card, that the provider refused the key (`rejected`) or could not be reached (`unreachable`)", body = Value),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 403, description = "The request carried no proof it came from the user"),
    )
)]
pub async fn submit_secrets(
    State(_state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<SubmitSecretsRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match user_action_proof(&headers) {
        UserActionProof::Proven => {}
        UserActionProof::Unproven => {
            return Err((
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "status": "refused",
                    "error": UNPROVEN_REFUSAL,
                })),
            ))
        }
        UserActionProof::NoKeyInstalled => {
            return Err((
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "status": "refused",
                    "error": NO_KEY_REFUSAL,
                })),
            ))
        }
    }

    if request.cancelled {
        let delivered = cancel_credentials(&request.id);
        return Ok(Json(serde_json::json!({
            "status": if delivered { "cancelled" } else { "unknown" },
        })));
    }

    Ok(Json(
        match submit_any_credentials(&request.id, request.values, request.save_anyway).await {
            SubmitOutcome::Configured { configured_keys } => serde_json::json!({
                "status": "configured",
                "configuredKeys": configured_keys,
            }),
            SubmitOutcome::Incomplete { missing } => serde_json::json!({
                "status": "incomplete",
                "missing": missing,
            }),
            SubmitOutcome::Unknown => serde_json::json!({ "status": "unknown" }),
            SubmitOutcome::Failed { reason } => serde_json::json!({
                "status": "failed",
                "reason": reason,
            }),
            // A provider card's candidate check: the card stays open with a fixed sentence
            // (and the provider's own words as detail), so the person can type the key again.
            SubmitOutcome::Rejected { sentence, detail } => serde_json::json!({
                "status": "rejected",
                "sentence": sentence,
                "detail": detail,
            }),
            // The provider's address did not answer: the card offers Save anyway.
            SubmitOutcome::Unreachable { sentence, address } => serde_json::json!({
                "status": "unreachable",
                "sentence": sentence,
                "address": address,
            }),
        },
    ))
}

/// ⚠ Written for a MODEL to read, in the register `SESSION_OUT_OF_REACH` uses:
/// it forecloses a retry and never suggests that typing the value into the chat
/// could work. A refusal that invited one would be asking the user to do the
/// exact thing this whole feature exists to stop.
/// The two approval refusals. They are deliberately NOT the credential strings
/// below: an approval is a yes/no on an action the model already proposed, so
/// "do not ask for the value in chat" would be answering a question nobody
/// asked. The second one is the browser-mode case — `biorouter serve` starts
/// the daemon with `Stdio::null()`, so no proof-of-user digest is ever
/// installed and this approval can never be granted here, by anyone.
pub const UNPROVEN_APPROVAL_REFUSAL: &str =
    "This decision belongs to the person at the keyboard. Approve it in Biorouter's own \
     dialog rather than over the API.";

pub const NO_KEY_APPROVAL_REFUSAL: &str =
    "This Biorouter daemon was started without a way to tell a person from a model, so an \
     approval like this one cannot be granted here. Run the action in the desktop app, or \
     at a terminal with the Biorouter CLI.";

pub const UNPROVEN_REFUSAL: &str =
    "Credentials can only be submitted by the person at the keyboard, \
     through Biorouter's own dialog. Do not retry, and do not ask for the value in chat — \
     a value in a chat message cannot configure anything and would expose it. \
     Tell the user the dialog is waiting for them.";

pub const NO_KEY_REFUSAL: &str =
    "This Biorouter daemon was started without a way to tell a person from a model, \
     so it cannot accept credentials over HTTP. Configure them at a terminal with \
     `biorouter extension install <bundle>`, which prompts with echo off.";

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ElicitationResponseRequest {
    session_id: String,
    id: String,
    /// The answer, one value for each field.
    data: Option<Value>,
    /// The person passed on the question, or wrote something else instead.
    #[serde(default)]
    declined: bool,
    /// Nobody was there to answer.
    #[serde(default)]
    cancelled: bool,
}

impl ElicitationResponseRequest {
    /// How the question ends, if the request says exactly one thing and an answer is of a size the
    /// chat can keep.
    fn outcome(self) -> Option<ElicitationOutcome> {
        match (self.data, self.declined, self.cancelled) {
            (Some(data), false, false) => (data.is_object()
                && serde_json::to_vec(&data).is_ok_and(|bytes| bytes.len() <= 16 * 1024))
            .then_some(ElicitationOutcome::Answered(data)),
            (None, true, false) => Some(ElicitationOutcome::Skipped),
            (None, false, true) => Some(ElicitationOutcome::Nobody),
            _ => None,
        }
    }
}

#[utoipa::path(
    post,
    path = "/action-required/elicitation",
    request_body = ElicitationResponseRequest,
    responses(
        (status = 200, description = "Delivered to the live ordinary elicitation", body = Value),
        (status = 400, description = "Invalid response shape", body = Value),
        (status = 403, description = "Verified human authority required", body = Value),
        (status = 409, description = "No matching live ordinary elicitation, or answer recorded after waiter ended", body = Value),
        (status = 413, description = "Response exceeds size bound"),
        (status = 500, description = "Persistence failed or completion outcome is unknown", body = Value)
    )
)]
pub async fn respond_to_elicitation(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ElicitationResponseRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if !matches!(user_action_proof(&headers), UserActionProof::Proven) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "status":"refused", "error":"Verified human authority is required to answer this request"
            })),
        ));
    }
    let valid_id =
        |id: &str| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control);
    let (session_id, id) = (request.session_id.clone(), request.id.clone());
    let outcome = request
        .outcome()
        .filter(|_| valid_id(&session_id) && valid_id(&id));
    let Some(outcome) = outcome else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "status":"refused", "error":"Provide bounded session_id and id, and exactly one of an object data response of at most 16 KiB, declined:true or cancelled:true"
            })),
        ));
    };
    let data = match &outcome {
        ElicitationOutcome::Answered(data) => Some(data),
        _ => None,
    };
    // The answer is checked against the request's form as it is claimed, so one that does
    // not fit is refused with the request still waiting (a value outside a field's choices,
    // a field the form did not ask for, a wrong type, a missing required field).
    let claim = biorouter::action_required_manager::ActionRequiredManager::global()
        .claim_ordinary_elicitation(&session_id, &id, data)
        .map_err(|refusal| match refusal {
            biorouter::action_required_manager::ElicitationClaimRefusal::Unknown => {
                elicitation_unknown()
            }
            biorouter::action_required_manager::ElicitationClaimRefusal::Invalid(problem) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "status": "invalid",
                    "error": format!(
                        "This answer does not fit the request: {problem} Nothing was sent; the request is still waiting for an answer."
                    )
                })),
            ),
        })?;
    if claim.is_closed() {
        return Err(elicitation_unknown());
    }
    // The claimed decision owns its completion even if the HTTP client leaves.
    // Cancelling mid-persist could otherwise record an answer without delivery.
    tokio::spawn(complete_elicitation(state, claim, id, outcome))
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({
            "status":"outcome_unknown", "error":"Elicitation response completion was interrupted; inspect session history before continuing"
        }))))?
}

fn elicitation_unknown() -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(serde_json::json!({
            "status":"unknown", "error":"No matching live ordinary elicitation is waiting in this session; refresh the session before continuing"
        })),
    )
}

async fn complete_elicitation(
    state: Arc<AppState>,
    claim: biorouter::action_required_manager::OrdinaryElicitationClaim,
    request_id: String,
    outcome: ElicitationOutcome,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    use biorouter::agents::{AgentEvent, PersistedMessage};
    use biorouter::conversation::message::{Message, MessageContent};
    use biorouter::session_events::{publish, SessionBusEvent};
    if claim.is_closed() {
        return Err(elicitation_unknown());
    }
    let session_id = claim.session_id().to_owned();
    let stored = |data: Value| {
        Message::user()
            .with_content(MessageContent::action_required_elicitation_response(
                request_id.clone(),
                data,
            ))
            .agent_only()
    };
    // What the chat shows of it: the words the person chose, as if they had sent them. The row
    // above holds the values, for the model and for the question's own card.
    let mut words = String::new();
    let mut message = match &outcome {
        ElicitationOutcome::Answered(data) => {
            words = claim.readable(data);
            stored(data.clone())
        }
        ElicitationOutcome::Skipped => stored(Value::Null),
        ElicitationOutcome::Nobody => Message::user()
            .with_text(format!("Cancelled input request {request_id}."))
            .user_only(),
    };
    state.session_manager().add_message_adopting_uid(&session_id, &mut message).await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({
            "status":"persistence_failed", "error":"The answer could not be recorded; the waiting request was interrupted without delivering it"
        }))))?;
    let message_id = message.id.clone().ok_or_else(|| (StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({"status":"outcome_unknown","error":"The recorded answer has no authoritative message identity"}))))?;
    let mut rows = vec![message];
    // If the question ended while its answer was being stored, the window sends these words as a
    // message, so they are not shown here too.
    if !words.is_empty() && !claim.is_closed() {
        let mut shown = Message::user().with_text(words).user_only();
        match state
            .session_manager()
            .add_message_adopting_uid(&session_id, &mut shown)
            .await
        {
            Ok(_) => rows.push(shown),
            // The answer itself is recorded, so the agent still gets it.
            Err(error) => tracing::warn!("an answer's words were not stored: {error}"),
        }
    }
    let persisted = rows
        .iter()
        .filter_map(|row| {
            row.id.clone().map(|id| PersistedMessage {
                id,
                user_visible: row.is_user_visible(),
            })
        })
        .collect();
    for row in rows {
        publish(
            &session_id,
            SessionBusEvent::Agent(AgentEvent::Message(row)),
        );
    }
    publish(
        &session_id,
        SessionBusEvent::Agent(AgentEvent::MessagesPersisted(persisted)),
    );
    if claim.finish(outcome) == biorouter::pending_user_action::ResolveOutcome::Delivered {
        Ok(Json(
            serde_json::json!({"status":"delivered","message_id":message_id}),
        ))
    } else {
        Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "status":"recorded_not_delivered", "message_id":message_id,
                "error":"The answer was recorded, but the waiting request ended before delivery; inspect session history before continuing"
            })),
        ))
    }
}

/// What a person did with a Crew step card. Only dismissing it: the step itself (signing in,
/// unlocking the vault, trusting a key) is done in the person's own window, and the call that
/// parked the card reads the daemon to learn whether it was.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum CrewStepOutcome {
    Dismiss,
}

/// Dismissing a Crew step card (`POST /action-required/crew-step`).
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CrewStepResponseRequest {
    /// The card's ID, as the `crewStep` message carries it.
    id: String,
    /// The chat the card is in.
    session_id: String,
    outcome: CrewStepOutcome,
}

/// Dismiss a Crew step card.
///
/// The call that parked the card is released as cancelled and says the step was not done. A
/// dismissal grants nothing and can never mean the step was done, because a Crew step accepts
/// no outcome but cancelled (`UserActionRequest::CrewStep`), so it needs no proof beyond what
/// reaching the chat needs. It names a chat, so it asks `session_reach` first, as every route
/// that names one does: a private chat's card is out of reach to a caller holding only the
/// daemon secret, and an unknown chat is refused the same way, so the answer discloses nothing
/// about which chats exist. It reaches only a Crew step card in the session posted, never an
/// approval or a credential card, so anything else answers 404 as an unknown ID does.
#[utoipa::path(
    post,
    path = "/action-required/crew-step",
    request_body = CrewStepResponseRequest,
    responses(
        (status = 200, description = "Dismissed: the call that parked the card was released", body = Value),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 403, description = "Refused by a privacy boundary: the named chat is private (or absent, and a caller out of reach is told the same thing for both) and the request carried neither the user-action proof nor a private caller (body = plain text)"),
        (status = 404, description = "No Crew step card with that ID is waiting in that chat", body = Value),
    )
)]
pub async fn dismiss_crew_step(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<CrewStepResponseRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use biorouter::pending_user_action::{PendingUserActions, ResolveOutcome as Resolved};
    // The gate first, before the registry is read: a 404 for a private chat's card would tell
    // a caller out of reach that the chat exists.
    if let Err(refusal) =
        super::session_reach::session_reach(state.session_manager(), &request.session_id, &headers)
            .await
    {
        return refusal.into_response();
    }
    let CrewStepOutcome::Dismiss = request.outcome;
    match PendingUserActions::global().dismiss_crew_step(&request.session_id, &request.id) {
        Resolved::Delivered => Json(serde_json::json!({ "status": "dismissed" })).into_response(),
        _ => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "status": "unknown",
                "error": "No Crew step is waiting with that ID in this chat.",
            })),
        )
            .into_response(),
    }
}

/// Dismissing a model step card (`POST /action-required/model-step/dismiss`).
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelStepDismissRequest {
    /// The card's ID, as the `modelStep` message carries it.
    id: String,
    /// The chat the card is in.
    session_id: String,
}

/// Dismiss a model step card: an install or a coding agent sign-in a chat asked for.
///
/// Held to [`dismiss_crew_step`]'s rule: the call that parked the card is released as
/// cancelled and says nothing was installed or signed in; a dismissal grants nothing, because a
/// model step accepts no outcome but cancelled (`UserActionRequest::ModelStep`). It names a
/// chat, so it asks `session_reach` first, and it reaches only a model step card in that chat.
#[utoipa::path(
    post,
    path = "/action-required/model-step/dismiss",
    request_body = ModelStepDismissRequest,
    responses(
        (status = 200, description = "Dismissed: the call that parked the card was released", body = Value),
        (status = 401, description = "Unauthorized - invalid secret key"),
        (status = 403, description = "Refused by a privacy boundary: the named chat is private (or absent) and the request carried neither the user-action proof nor a private caller (body = plain text)"),
        (status = 404, description = "No model step card with that ID is waiting in that chat", body = Value),
    )
)]
pub async fn dismiss_model_step(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<ModelStepDismissRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use biorouter::pending_user_action::{PendingUserActions, ResolveOutcome as Resolved};
    if let Err(refusal) =
        super::session_reach::session_reach(state.session_manager(), &request.session_id, &headers)
            .await
    {
        return refusal.into_response();
    }
    match PendingUserActions::global().dismiss_model_step(&request.session_id, &request.id) {
        Resolved::Delivered => Json(serde_json::json!({ "status": "dismissed" })).into_response(),
        _ => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "status": "unknown",
                "error": "No model step is waiting with that ID in this chat.",
            })),
        )
            .into_response(),
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/action-required/elicitation",
            post(respond_to_elicitation).layer(axum::extract::DefaultBodyLimit::max(20 * 1024)),
        )
        .route(
            "/action-required/tool-confirmation",
            post(confirm_tool_action),
        )
        .route("/action-required/secrets", post(submit_secrets))
        .route("/action-required/crew-step", post(dismiss_crew_step))
        .route(
            "/action-required/model-step/dismiss",
            post(dismiss_model_step),
        )
        .with_state(state)
}

#[cfg(test)]
#[path = "action_required/stale_card_tests.rs"]
mod stale_card;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[serial_test::serial]
    async fn session_approval_does_not_consume_an_ordinary_confirmation() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        use crate::routes::session::diverge_tests::{
            install_test_user_action_key, TEST_USER_ACTION_KEY,
        };
        use biorouter::pending_user_action::{
            PendingUserActions, ToolApprovalRequest, UserActionRequest,
        };

        install_test_user_action_key();
        let state = AppState::new().await.unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let session = state
            .session_manager()
            .create_session(
                workspace.path().to_path_buf(),
                "Synthetic ordinary approval".into(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        let agent = biorouter::agents::Agent::with_config(
            biorouter::agents::AgentConfig::new(
                Arc::new(biorouter::session::SessionManager::instance()),
                Arc::new(biorouter::config::permission::PermissionManager::new(
                    workspace.path().join("permissions"),
                )),
                None,
                biorouter::config::BioRouterMode::Approve,
            )
            .with_project_hooks(false),
        );
        state
            .agent_manager
            .register_agent(session.id.clone(), Arc::new(agent))
            .await;
        let parked = PendingUserActions::global().park(
            Some(&session.id),
            None,
            UserActionRequest::ToolApproval(ToolApprovalRequest {
                tool_name: "skills__searchSkills".into(),
                arguments: rmcp::object!({"query": "example formatting"}),
                prompt: None,
                risk: None,
                preview: None,
                requires_user_proof: false,
            }),
        );
        let mut headers = HeaderMap::new();
        headers.insert("X-User-Action", TEST_USER_ACTION_KEY.parse().unwrap());
        let confirm = |action: &str| {
            confirm_tool_action(
                State(state.clone()),
                headers.clone(),
                Json(ConfirmToolActionRequest {
                    id: parked.id().into(),
                    principal_type: PrincipalType::Tool,
                    action: action.into(),
                    session_id: session.id.clone(),
                }),
            )
        };

        let Json(refused) = confirm("allow_session").await.unwrap();
        assert_eq!(refused["status"], "unknown");
        assert!(PendingUserActions::global().is_pending(parked.id()));

        let Json(ordinary) = confirm("allow_once").await.unwrap();
        assert_eq!(ordinary["status"], "delivered");
        assert!(!PendingUserActions::global().is_pending(parked.id()));
        state
            .agent_manager
            .remove_session(&session.id)
            .await
            .unwrap();
        state
            .session_manager()
            .delete_session(&session.id)
            .await
            .unwrap();
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn a_folder_approval_key_cannot_reach_a_private_or_unknown_session() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        use crate::routes::session::diverge_tests::{
            install_test_user_action_key, TEST_USER_ACTION_KEY,
        };
        use biorouter::pending_user_action::{
            FolderAccessRequest, PendingUserActions, UserActionOutcome, UserActionRequest,
        };
        use biorouter::privacy::SessionClassification;
        use sha2::Digest;

        install_test_user_action_key();
        let folder_key = "synthetic-folder-only-approval-key";
        biorouter_server::auth::install_folder_access_action_digest(Some(
            sha2::Sha256::digest(folder_key.as_bytes()).into(),
        ));
        let mut browser_headers = HeaderMap::new();
        browser_headers.insert("X-Folder-Access-Key", folder_key.parse().unwrap());
        assert_eq!(
            biorouter_server::auth::folder_access_action_proof(&browser_headers),
            UserActionProof::Proven
        );
        let state = AppState::new().await.unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let session = state
            .session_manager()
            .create_session(
                workspace.path().to_path_buf(),
                "Synthetic private folder approval".to_string(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        state
            .session_manager()
            .update(&session.id)
            .raise_privacy(SessionClassification::Private, "synthetic-folder-approval")
            .apply()
            .await
            .unwrap();
        let park = |session: &str| {
            PendingUserActions::global().park(
                Some(session),
                None,
                UserActionRequest::FolderAccess(FolderAccessRequest {
                    action_id: uuid::Uuid::new_v4().to_string(),
                    tool_name: "developer__text_editor".to_string(),
                    folder: workspace.path().display().to_string(),
                    access: "read-only".to_string(),
                    once_descendants: false,
                    files: vec!["synthetic-result.txt".to_string()],
                }),
            )
        };
        let private = park(&session.id);
        let unknown_session = uuid::Uuid::new_v4().to_string();
        let unknown = park(&unknown_session);
        for (session_id, id) in [
            (&session.id, private.id()),
            (&unknown_session, unknown.id()),
        ] {
            let result = confirm_tool_action(
                State(state.clone()),
                browser_headers.clone(),
                Json(ConfirmToolActionRequest {
                    id: id.to_string(),
                    principal_type: PrincipalType::Tool,
                    action: "allow_once".to_string(),
                    session_id: session_id.clone(),
                }),
            )
            .await;
            assert_eq!(result.err().unwrap().0, StatusCode::FORBIDDEN);
            assert!(PendingUserActions::global().is_pending(id));
            assert!(biorouter::folder_access::FolderAccessManager::global()
                .list_session(session_id)
                .is_empty());
        }
        let mut native_headers = HeaderMap::new();
        native_headers.insert("X-User-Action", TEST_USER_ACTION_KEY.parse().unwrap());
        let response = confirm_tool_action(
            State(state.clone()),
            native_headers,
            Json(ConfirmToolActionRequest {
                id: private.id().to_string(),
                principal_type: PrincipalType::Tool,
                action: "allow_once".to_string(),
                session_id: session.id.clone(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(response.0["status"], "delivered");
        assert!(matches!(
            private.wait(std::time::Duration::from_secs(1), None).await,
            UserActionOutcome::Approved {
                permission: Permission::AllowOnce
            }
        ));
        state
            .session_manager()
            .delete_session(&session.id)
            .await
            .unwrap();
    }

    /// The hand-written `Debug` impl on [`SubmitSecretsRequest`] is the only
    /// thing keeping a passcode out of a `tracing` line, a panic message, or a
    /// test failure that happens to format the request. Because it is written
    /// rather than derived, a later `#[derive(Debug)]` would restore the leak
    /// while every other test in this file kept passing -- the logs surface is
    /// the one credential surface with no other assertion on it.
    #[test]
    fn the_debug_impl_names_the_keys_and_never_the_values() {
        let req: SubmitSecretsRequest = serde_json::from_value(serde_json::json!({
            "id": "card-1",
            "values": {
                "SPOKEAGENT_PASSCODE": "hunter2-the-actual-secret",
                "UCSF_TOKEN": "second-secret-value",
            },
            "cancelled": false,
        }))
        .unwrap();

        for rendered in [format!("{req:?}"), format!("{req:#?}")] {
            assert!(
                !rendered.contains("hunter2-the-actual-secret"),
                "a credential value reached a Debug rendering: {rendered}"
            );
            assert!(
                !rendered.contains("second-secret-value"),
                "a credential value reached a Debug rendering: {rendered}"
            );
            assert!(
                rendered.contains("SPOKEAGENT_PASSCODE"),
                "the key names are what make this type debuggable: {rendered}"
            );
            assert!(
                rendered.contains("card-1"),
                "the card id should survive: {rendered}"
            );
        }
    }

    mod integration_tests {
        use super::*;
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        #[tokio::test(flavor = "multi_thread")]
        async fn test_tool_confirmation_endpoint() {
            let state = AppState::new().await.unwrap();

            let app = routes(state);

            let request = Request::builder()
                .uri("/action-required/tool-confirmation")
                .method("POST")
                .header("content-type", "application/json")
                .header("x-secret-key", "test-secret")
                .body(Body::from(
                    serde_json::to_string(&ConfirmToolActionRequest {
                        id: "test-id".to_string(),
                        principal_type: PrincipalType::Tool,
                        action: "allow_once".to_string(),
                        session_id: "test-session".to_string(),
                    })
                    .unwrap(),
                ))
                .unwrap();

            let response = app.oneshot(request).await.unwrap();

            assert_eq!(response.status(), StatusCode::OK);
        }

        fn post(action: &str, id: &str, session_id: &str) -> Request<Body> {
            post_with_user_action(action, id, session_id, None)
        }

        fn post_with_user_action(
            action: &str,
            id: &str,
            session_id: &str,
            user_action: Option<&str>,
        ) -> Request<Body> {
            let mut builder = Request::builder()
                .uri("/action-required/tool-confirmation")
                .method("POST")
                .header("content-type", "application/json")
                .header("x-secret-key", "test-secret");
            if let Some(proof) = user_action {
                builder = builder.header("X-User-Action", proof);
            }
            builder
                .body(Body::from(
                    serde_json::to_string(&ConfirmToolActionRequest {
                        id: id.to_string(),
                        principal_type: PrincipalType::Tool,
                        action: action.to_string(),
                        session_id: session_id.to_string(),
                    })
                    .unwrap(),
                ))
                .unwrap()
        }

        async fn body_json(response: axum::response::Response) -> Value {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        }

        fn parked_approval(session_id: &str) -> biorouter::pending_user_action::PendingUserAction {
            parked_approval_requiring(session_id, false)
        }

        fn parked_approval_requiring(
            session_id: &str,
            requires_user_proof: bool,
        ) -> biorouter::pending_user_action::PendingUserAction {
            use biorouter::pending_user_action::{
                PendingUserActions, ToolApprovalRequest, UserActionRequest,
            };

            PendingUserActions::global().park(
                Some(session_id),
                None,
                UserActionRequest::ToolApproval(ToolApprovalRequest {
                    tool_name: "developer__shell".to_string(),
                    arguments: serde_json::Map::new(),
                    prompt: None,
                    risk: None,
                    preview: None,
                    requires_user_proof,
                }),
            )
        }

        fn unique_session(prefix: &str) -> String {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            format!("{prefix}-{}-{sequence}", std::process::id())
        }

        fn dismiss(id: &str, session_id: &str) -> Request<Body> {
            dismiss_with_user_action(id, session_id, None)
        }

        fn dismiss_with_user_action(
            id: &str,
            session_id: &str,
            user_action: Option<&str>,
        ) -> Request<Body> {
            let mut builder = Request::builder()
                .uri("/action-required/crew-step")
                .method("POST")
                .header("content-type", "application/json")
                .header("x-secret-key", "test-secret");
            if let Some(proof) = user_action {
                builder = builder.header("X-User-Action", proof);
            }
            builder
                .body(Body::from(
                    serde_json::json!({"id": id, "session_id": session_id, "outcome": "dismiss"})
                        .to_string(),
                ))
                .unwrap()
        }

        fn parked_crew_step(session_id: &str) -> biorouter::pending_user_action::PendingUserAction {
            use biorouter::conversation::message::{CrewStepRequest, CrewVaultAction};
            use biorouter::pending_user_action::{PendingUserActions, UserActionRequest};
            PendingUserActions::global().park(
                Some(session_id),
                None,
                UserActionRequest::CrewStep(CrewStepRequest::Vault {
                    action: CrewVaultAction::Unlock,
                }),
            )
        }

        /// A chat in the store: public as a new chat is, or raised to private.
        async fn stored_chat(state: &AppState, private: bool) -> String {
            let session = state
                .session_manager()
                .create_session(
                    std::env::temp_dir(),
                    "Synthetic Crew step dismissal".to_string(),
                    biorouter::session::SessionType::User,
                )
                .await
                .unwrap();
            if private {
                state
                    .session_manager()
                    .update(&session.id)
                    .raise_privacy(
                        biorouter::privacy::SessionClassification::Private,
                        "synthetic-crew-step",
                    )
                    .apply()
                    .await
                    .unwrap();
            }
            session.id
        }

        async fn body_text(response: axum::response::Response) -> String {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        }

        /// Dismissing a Crew step card in a public chat releases its call as cancelled, from the
        /// chat that shows it, with only the daemon secret: a dismissal grants nothing, and a
        /// public chat is in every caller's reach. Naming another chat reaches nothing.
        #[tokio::test(flavor = "multi_thread")]
        #[serial_test::serial]
        async fn dismissing_a_crew_step_releases_it_as_cancelled() {
            use crate::routes::session::diverge_tests::install_test_user_action_key;
            use biorouter::pending_user_action::UserActionOutcome;
            install_test_user_action_key();
            let state = AppState::new().await.unwrap();
            let session = stored_chat(&state, false).await;
            let other = stored_chat(&state, false).await;
            let parked = parked_crew_step(&session);
            let id = parked.id().to_string();
            let app = routes(state);

            let foreign = app.clone().oneshot(dismiss(&id, &other)).await.unwrap();
            assert_eq!(foreign.status(), StatusCode::NOT_FOUND);

            let response = app.oneshot(dismiss(&id, &session)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(body_json(response).await["status"], "dismissed");
            assert_eq!(
                parked.wait(std::time::Duration::from_secs(5), None).await,
                UserActionOutcome::Cancelled
            );
        }

        /// A private chat's card is out of reach to a caller holding only the daemon secret, or
        /// a key that is not the person's: refused with `session_reach`'s own words, and left
        /// waiting. The person's proof dismisses it.
        #[tokio::test(flavor = "multi_thread")]
        #[serial_test::serial]
        async fn a_private_chats_crew_step_is_dismissed_only_with_the_persons_proof() {
            use crate::routes::session::diverge_tests::{
                install_test_user_action_key, TEST_USER_ACTION_KEY,
            };
            use crate::routes::session_reach::SESSION_OUT_OF_REACH;
            use biorouter::pending_user_action::{PendingUserActions, UserActionOutcome};
            install_test_user_action_key();
            let state = AppState::new().await.unwrap();
            let session = stored_chat(&state, true).await;
            let parked = parked_crew_step(&session);
            let id = parked.id().to_string();
            let app = routes(state);

            for proof in [None, Some("not-the-user-key")] {
                let refused = app
                    .clone()
                    .oneshot(dismiss_with_user_action(&id, &session, proof))
                    .await
                    .unwrap();
                assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{proof:?}");
                assert_eq!(body_text(refused).await, SESSION_OUT_OF_REACH);
                assert!(PendingUserActions::global().is_pending(&id));
            }

            let response = app
                .oneshot(dismiss_with_user_action(
                    &id,
                    &session,
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(body_json(response).await["status"], "dismissed");
            assert_eq!(
                parked.wait(std::time::Duration::from_secs(5), None).await,
                UserActionOutcome::Cancelled
            );
        }

        /// An unknown ID, or a card that is not a Crew step, is a 404 to a caller that reaches
        /// the chat: this door can never cancel an approval. A chat that is not in the store is
        /// refused to a caller out of reach exactly as a private one is, so the answer never
        /// says which chats exist.
        #[tokio::test(flavor = "multi_thread")]
        #[serial_test::serial]
        async fn dismissing_an_unknown_or_other_card_is_not_found() {
            use crate::routes::session::diverge_tests::{
                install_test_user_action_key, TEST_USER_ACTION_KEY,
            };
            use crate::routes::session_reach::SESSION_OUT_OF_REACH;
            use biorouter::pending_user_action::PendingUserActions;
            install_test_user_action_key();
            let session = unique_session("crew-step-unknown");
            let app = routes(AppState::new().await.unwrap());
            let unproven = app
                .clone()
                .oneshot(dismiss("no-such-card", &session))
                .await
                .unwrap();
            assert_eq!(unproven.status(), StatusCode::FORBIDDEN);
            assert_eq!(body_text(unproven).await, SESSION_OUT_OF_REACH);

            let proven =
                |id: &str| dismiss_with_user_action(id, &session, Some(TEST_USER_ACTION_KEY));
            let response = app.clone().oneshot(proven("no-such-card")).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(body_json(response).await["status"], "unknown");

            let approval = parked_approval(&session);
            let response = app.oneshot(proven(approval.id())).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(PendingUserActions::global().is_pending(approval.id()));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_foreign_confirmation_is_unknown_and_the_owner_can_still_answer() {
            use biorouter::pending_user_action::{PendingUserActions, UserActionOutcome};

            let owner = unique_session("owner");
            let foreign = unique_session("foreign");
            let parked = parked_approval(&owner);
            let id = parked.id().to_string();
            let app = routes(AppState::new().await.unwrap());

            let response = app
                .clone()
                .oneshot(post("allow_once", &id, &foreign))
                .await
                .unwrap();
            assert_eq!(body_json(response).await["status"], "unknown");
            assert!(
                PendingUserActions::global().is_pending(&id),
                "a foreign post must leave the real waiter parked"
            );

            let response = app.oneshot(post("allow_once", &id, &owner)).await.unwrap();
            assert_eq!(body_json(response).await["status"], "delivered");
            assert!(matches!(
                parked.wait(std::time::Duration::from_secs(5), None).await,
                UserActionOutcome::Approved { .. }
            ));
        }

        #[tokio::test(flavor = "multi_thread")]
        #[serial_test::serial]
        async fn a_proof_required_authorization_cannot_be_answered_by_daemon_http_alone() {
            use crate::routes::session::diverge_tests::{
                install_test_user_action_key, TEST_USER_ACTION_KEY,
            };
            use biorouter::pending_user_action::{PendingUserActions, UserActionOutcome};

            install_test_user_action_key();
            let session = unique_session("proof-required");
            let parked = parked_approval_requiring(&session, true);
            let id = parked.id().to_string();
            let app = routes(AppState::new().await.unwrap());

            let no_proof = app
                .clone()
                .oneshot(post("allow_once", &id, &session))
                .await
                .unwrap();
            assert_eq!(no_proof.status(), StatusCode::FORBIDDEN);
            assert!(PendingUserActions::global().is_pending(&id));

            let wrong_proof = app
                .clone()
                .oneshot(post_with_user_action(
                    "allow_once",
                    &id,
                    &session,
                    Some("not-the-user-key"),
                ))
                .await
                .unwrap();
            assert_eq!(wrong_proof.status(), StatusCode::FORBIDDEN);
            assert!(PendingUserActions::global().is_pending(&id));

            let approved = app
                .oneshot(post_with_user_action(
                    "allow_once",
                    &id,
                    &session,
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(approved.status(), StatusCode::OK);
            assert!(matches!(
                parked.wait(std::time::Duration::from_secs(5), None).await,
                UserActionOutcome::Approved { .. }
            ));
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_authorized_relay_resolves_using_the_origin_session() {
            use biorouter::pending_user_action::UserActionOutcome;

            let origin_session = unique_session("origin");
            let relay_session = unique_session("relay");
            let parked = parked_approval(&origin_session);
            let origin = approval_relay::AskId {
                session_id: origin_session.clone(),
                request_id: parked.id().to_string(),
            };
            let tool_request = biorouter::conversation::message::ToolRequest {
                id: origin.request_id.clone(),
                tool_call: Ok(rmcp::model::CallToolRequestParams {
                    meta: None,
                    name: "developer__shell".into(),
                    arguments: Some(serde_json::Map::new()),
                    task: None,
                }),
                metadata: None,
                tool_meta: None,
            };
            approval_relay::register(
                origin.clone(),
                approval_relay::AskKey::for_request(&tool_request).unwrap(),
                approval_relay::AskClass::Delegable,
                relay_session.clone(),
                "/relay-test".to_string(),
            );
            approval_relay::add_surface(&origin, &origin_session);
            approval_relay::add_surface(&origin, &relay_session);
            let app = routes(AppState::new().await.unwrap());

            let response = app
                .oneshot(post("allow_once", &origin.request_id, &relay_session))
                .await
                .unwrap();
            assert_eq!(body_json(response).await["status"], "delivered");
            assert!(matches!(
                parked.wait(std::time::Duration::from_secs(5), None).await,
                UserActionOutcome::Approved { .. }
            ));
            approval_relay::forget(&origin);
        }

        /// BR-71 Task 36b, A-4/A-5 **on the wire**. Everything else about the
        /// relay is unit-tested inside `biorouter`; this is the only test that
        /// proves the endpoint consults it at all. Without it the handler could
        /// ignore the relay entirely — a decision posted from the escalation
        /// surface would fall through to `get_agent_for_route(root)`, find no
        /// prompt parked there, report `unknown`, and leave the child's turn
        /// waiting out its timeout — and every unit test would still pass.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_decision_from_the_escalation_surface_resolves_the_origins_ask_once() {
            let state = AppState::new().await.unwrap();
            let app = routes(state);

            let tool_request = biorouter::conversation::message::ToolRequest {
                id: "br71-call-1".to_string(),
                tool_call: Ok(rmcp::model::CallToolRequestParams {
                    meta: None,
                    name: "acme__widget".into(),
                    arguments: Some(serde_json::Map::new()),
                    task: None,
                }),
                metadata: None,
                tool_meta: None,
            };
            let origin = approval_relay::AskId {
                session_id: "br71-child".to_string(),
                request_id: "br71-call-1".to_string(),
            };
            approval_relay::register(
                origin.clone(),
                approval_relay::AskKey::for_request(&tool_request).unwrap(),
                approval_relay::AskClass::Delegable,
                "br71-root".to_string(),
                "/br71/work".to_string(),
            );
            approval_relay::add_surface(&origin, "br71-child");
            approval_relay::add_surface(&origin, "br71-root");

            // The user clicks Allow in the ROOT's chat — a session that is NOT
            // the one whose agent is parked on this request id.
            let response = app
                .clone()
                .oneshot(post("allow_once", "br71-call-1", "br71-root"))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_json(response).await;
            assert_eq!(
                body["dismissed"],
                serde_json::json!(["br71-child"]),
                "the origin's own card must be named for dismissal, or it stays pending forever"
            );

            // Clicking again — in either place — is a no-op, not a second grant.
            let response = app
                .clone()
                .oneshot(post("deny", "br71-call-1", "br71-child"))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(body_json(response).await["status"], "already_resolved");

            approval_relay::forget(&origin);
        }
    }

    mod elicitation_tests {
        use super::*;
        use crate::routes::session::diverge_tests::{
            install_test_user_action_key, TEST_USER_ACTION_KEY,
        };
        use axum::http::HeaderMap;
        use biorouter::action_required_manager::ActionRequiredManager;
        use biorouter::agents::AgentEvent;
        use biorouter::conversation::message::{
            ActionRequiredData, MessageContent, SecretDestination, SecretKeyRequest,
        };
        use biorouter::pending_user_action::{
            PendingUserActions, SecretsRequest, ToolApprovalRequest, UserActionRequest,
        };
        use biorouter::session_events::{self, SessionBusEvent};
        use serial_test::serial;

        /// How long a question here waits for its answer: far longer than any deadline these
        /// tests set, so one that ended was ended by the route, never by running out of time.
        const QUESTION_WAITS: std::time::Duration = std::time::Duration::from_secs(600);

        async fn wait_for_ordinary_card(
            session_id: &str,
        ) -> (
            String,
            tokio::task::JoinHandle<anyhow::Result<Option<Value>>>,
        ) {
            wait_for_card_asking(session_id, serde_json::json!({"type":"object"})).await
        }

        async fn wait_for_card_asking(
            session_id: &str,
            schema: Value,
        ) -> (
            String,
            tokio::task::JoinHandle<anyhow::Result<Option<Value>>>,
        ) {
            let manager = ActionRequiredManager::global();
            let session_id = session_id.to_owned();
            let waiter_session_id = session_id.clone();
            let waiter = tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Which cohort?".into(),
                        schema,
                        QUESTION_WAITS,
                        Some(&waiter_session_id),
                    )
                    .await
            });
            for _ in 0..100 {
                for message in manager.drain_requests(&session_id) {
                    for content in message.content {
                        if let MessageContent::ActionRequired(action) = content {
                            if let ActionRequiredData::Elicitation { id, .. } = action.data {
                                return (id, waiter);
                            }
                        }
                    }
                }
                tokio::task::yield_now().await;
            }
            waiter.abort();
            panic!("ordinary elicitation card was not published");
        }

        fn proven_headers() -> HeaderMap {
            install_test_user_action_key();
            let mut headers = HeaderMap::new();
            headers.insert("X-User-Action", TEST_USER_ACTION_KEY.parse().unwrap());
            headers
        }

        fn secret_request() -> SecretsRequest {
            SecretsRequest {
                prompt: "Synthetic secret".into(),
                keys: vec![SecretKeyRequest {
                    key: "SYNTHETIC_SECRET".into(),
                    label: "Synthetic secret".into(),
                    description: None,
                    required: true,
                    hint: None,
                }],
                destination: SecretDestination::Keyring,
            }
        }

        async fn respond(
            state: Arc<AppState>,
            headers: HeaderMap,
            request: ElicitationResponseRequest,
        ) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
            respond_to_elicitation(State(state), headers, Json(request)).await
        }

        /// The probe's answer, a value outside a field's choices plus a key the form never
        /// asked for, used to reach the extension as `accept`. It is refused with 400 before
        /// anything is recorded, the card keeps waiting, and a fitting answer then delivers.
        #[tokio::test]
        #[serial]
        async fn an_answer_that_does_not_fit_the_form_is_refused_and_the_card_still_waits() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = state
                .session_manager()
                .create_session(
                    root.path().to_path_buf(),
                    "Synthetic validated elicitation".into(),
                    biorouter::session::session_manager::SessionType::User,
                )
                .await
                .unwrap()
                .id;
            let (id, waiter) = wait_for_card_asking(
                &session,
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "cohort": {
                            "type": "string",
                            "oneOf": [
                                { "const": "discovery", "title": "Discovery" },
                                { "const": "replication", "title": "Replication" }
                            ]
                        },
                        "samples": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["cohort"]
                }),
            )
            .await;
            let recorded = |state: Arc<AppState>, session: String| async move {
                state
                    .session_manager()
                    .get_session(&session, true)
                    .await
                    .unwrap()
                    .message_count
            };
            let before = recorded(Arc::clone(&state), session.clone()).await;
            for (answer, problem) in [
                (
                    serde_json::json!({ "cohort": "everyone", "admin": true }),
                    "'cohort' must be one of: Discovery, Replication.",
                ),
                (
                    serde_json::json!({ "cohort": "discovery", "admin": true }),
                    "'admin' is not a field this request asked for.",
                ),
                // A renderer event is follow-up text. Even the person's proof does not
                // make its context a set of answers to this ordinary form.
                (
                    serde_json::json!({
                        "cohort": "discovery",
                        "action": {
                            "name": "answer",
                            "surfaceId": id,
                            "sourceComponentId": "root",
                            "timestamp": "2026-01-01T00:00:00Z",
                            "context": {"samples": 3}
                        }
                    }),
                    "'action' is not a field this request asked for.",
                ),
                (
                    serde_json::json!({ "cohort": "discovery", "samples": "many" }),
                    "'samples' must be a whole number.",
                ),
                (serde_json::json!({}), "'cohort' is required."),
            ] {
                let (status, body) = respond(
                    Arc::clone(&state),
                    proven_headers(),
                    ElicitationResponseRequest {
                        session_id: session.clone(),
                        id: id.clone(),
                        data: Some(answer.clone()),
                        declined: false,
                        cancelled: false,
                    },
                )
                .await
                .expect_err("an answer outside the form is refused");
                assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
                assert_eq!(body["status"], "invalid", "{answer}");
                let error = body["error"].as_str().unwrap();
                assert!(error.contains(problem), "{answer}: {error}");
                assert!(error.contains("still waiting"), "{error}");
            }
            assert_eq!(
                recorded(Arc::clone(&state), session.clone()).await,
                before,
                "a refused answer is not recorded"
            );
            assert!(
                !waiter.is_finished(),
                "a refused answer leaves the card waiting"
            );

            let fitting = serde_json::json!({ "cohort": "replication", "samples": 3 });
            let delivered = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id,
                    data: Some(fitting.clone()),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect("a fitting answer delivers");
            assert_eq!(delivered.0["status"], "delivered");
            assert_eq!(waiter.await.unwrap().unwrap(), Some(fitting));
        }

        #[tokio::test]
        #[serial]
        async fn live_ordinary_elicitation_delivers_only_to_its_exact_session() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = state
                .session_manager()
                .create_session(
                    root.path().to_path_buf(),
                    "Synthetic ordinary elicitation".into(),
                    biorouter::session::session_manager::SessionType::User,
                )
                .await
                .unwrap()
                .id;
            let (id, waiter) = wait_for_ordinary_card(&session).await;
            let before_wrong = state
                .session_manager()
                .get_session(&session, true)
                .await
                .unwrap()
                .message_count;
            let wrong = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: "ordinary-other-session".into(),
                    id: id.clone(),
                    data: Some(serde_json::json!({"cohort":"wrong"})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("a foreign session must not answer the card");
            assert_eq!(wrong.0, StatusCode::CONFLICT);
            assert_eq!(
                state
                    .session_manager()
                    .get_session(&session, true)
                    .await
                    .unwrap()
                    .message_count,
                before_wrong
            );
            let mut events = session_events::subscribe(&session);

            let delivered = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: id.clone(),
                    data: Some(serde_json::json!({"cohort":"synthetic"})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect("live ordinary answer delivers");
            assert_eq!(delivered.0["status"], "delivered");
            assert!(delivered.0["message_id"].as_str().is_some());
            assert_eq!(
                waiter.await.unwrap().unwrap(),
                Some(serde_json::json!({"cohort":"synthetic"}))
            );
            let stored = state
                .session_manager()
                .get_session(&session, true)
                .await
                .unwrap();
            let conversation = stored.conversation.unwrap_or_default();
            let answer = conversation
                .iter()
                .find(|message| message.id.as_deref() == delivered.0["message_id"].as_str())
                .expect("delivered answer is persisted under the response message id");
            assert!(!answer.is_user_visible(), "answer remains agent-only");
            assert!(answer.is_agent_visible());
            let answer_json = serde_json::to_string(answer).unwrap();
            assert!(answer_json.contains("synthetic"));
            // The chat shows the same answer in words, right after it.
            let words = conversation.messages().last().unwrap();
            assert_eq!(words.as_concat_text(), "cohort: synthetic");
            assert!(words.is_user_visible() && !words.is_agent_visible());
            let mut published = Vec::new();
            for _ in 0..3 {
                let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv());
                published.push(event.await.unwrap().unwrap());
            }
            assert!(matches!(
                &published[..],
                [
                    SessionBusEvent::Agent(AgentEvent::Message(stored)),
                    SessionBusEvent::Agent(AgentEvent::Message(shown)),
                    SessionBusEvent::Agent(AgentEvent::MessagesPersisted(rows)),
                ] if stored.id == answer.id && shown.id == words.id
                    && rows.iter().map(|row| row.user_visible).eq([false, true])
            ));

            let before_replay = state
                .session_manager()
                .get_session(&session, true)
                .await
                .unwrap()
                .message_count;
            let replay = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id,
                    data: Some(serde_json::json!({"cohort":"replay"})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("a stale replay must be unknown");
            assert_eq!(replay.0, StatusCode::CONFLICT);
            assert_eq!(
                state
                    .session_manager()
                    .get_session(&session, true)
                    .await
                    .unwrap()
                    .message_count,
                before_replay
            );

            // A skip leaves one row: the question answered with nothing.
            let (skip_id, skip_waiter) = wait_for_ordinary_card(&session).await;
            let skipped = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: skip_id.clone(),
                    data: None,
                    declined: true,
                    cancelled: false,
                },
            )
            .await
            .expect("a skip is recorded");
            assert_eq!(skipped.0["status"], "delivered");
            assert!(skip_waiter.await.unwrap().unwrap().is_none());
            let stored = state.session_manager().get_session(&session, true).await;
            let stored = stored.unwrap().conversation.unwrap_or_default();
            assert_eq!(stored.messages().len(), before_replay + 1);
            let row = stored.messages().last().unwrap();
            assert!(!row.is_user_visible() && row.is_agent_visible());
            assert!(matches!(
                &row.content[..],
                [MessageContent::ActionRequired(action)] if matches!(
                    &action.data,
                    ActionRequiredData::ElicitationResponse { id, user_data }
                        if *id == skip_id && user_data.is_null()
                )
            ));

            let (cancel_id, cancel_waiter) = wait_for_ordinary_card(&session).await;
            let cancelled = respond(
                state.clone(),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: cancel_id,
                    data: None,
                    declined: false,
                    cancelled: true,
                },
            )
            .await
            .expect("ordinary cancellation is durably recorded");
            assert_eq!(cancelled.0["status"], "delivered");
            assert!(cancel_waiter.await.unwrap().unwrap().is_none());
            let cancelled_session = state
                .session_manager()
                .get_session(&session, true)
                .await
                .unwrap()
                .conversation
                .unwrap_or_default();
            let cancelled_row = cancelled_session
                .iter()
                .find(|message| {
                    serde_json::to_string(message)
                        .map(|value| value.contains("Cancelled input request"))
                        .unwrap_or(false)
                })
                .expect("cancellation receipt is persisted");
            assert!(cancelled_row.is_user_visible());
            assert!(!cancelled_row.is_agent_visible());
        }

        /// The question ends while its answer is being stored, so the window is told and sends the
        /// words as a message. The chat must not hold them already.
        #[tokio::test]
        #[serial]
        async fn an_answer_to_a_question_that_just_ended_is_not_shown_twice() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = state
                .session_manager()
                .create_session(
                    root.path().to_path_buf(),
                    "Synthetic late answer".into(),
                    biorouter::session::session_manager::SessionType::User,
                )
                .await
                .unwrap()
                .id;
            let (id, waiter) = wait_for_ordinary_card(&session).await;
            let answer = serde_json::json!({ "cohort": "late" });
            let claim = ActionRequiredManager::global()
                .claim_ordinary_elicitation(&session, &id, Some(&answer))
                .unwrap();

            // Nothing can be stored until the question has ended.
            let store = biorouter::session::SessionManager::shared_store_root();
            let store = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(store.join("sessions/sessions.db"));
            let mut holder = sqlx::ConnectOptions::connect(&store).await.unwrap();
            sqlx::query("BEGIN IMMEDIATE")
                .execute(&mut holder)
                .await
                .unwrap();
            let answered = ElicitationOutcome::Answered(answer);
            let mut storing = std::pin::pin!(complete_elicitation(
                Arc::clone(&state),
                claim,
                id,
                answered
            ));
            assert!(futures::poll!(&mut storing).is_pending());
            waiter.abort();
            assert!(waiter.await.unwrap_err().is_cancelled());
            sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();

            let (status, late) = storing.await.expect_err("the question had ended");
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(late.0["status"], "recorded_not_delivered");
            let stored = state.session_manager().get_session(&session, true).await;
            let stored = stored.unwrap().conversation.unwrap_or_default();
            assert_eq!(stored.messages().len(), 1, "{:?}", stored.messages());
            assert!(!stored.messages()[0].is_user_visible());
        }

        #[tokio::test]
        #[serial]
        async fn cancellation_cannot_consume_tool_or_secret_asks() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = format!("ordinary-cancel-{}", uuid::Uuid::new_v4());
            let approval = PendingUserActions::global().park(
                Some(&session),
                None,
                UserActionRequest::ToolApproval(ToolApprovalRequest {
                    tool_name: "synthetic_tool".into(),
                    arguments: serde_json::Map::new(),
                    prompt: None,
                    risk: None,
                    preview: None,
                    requires_user_proof: false,
                }),
            );
            let id = approval.id().to_string();
            let response = respond(
                Arc::clone(&state),
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: id.clone(),
                    data: None,
                    declined: false,
                    cancelled: true,
                },
            )
            .await
            .expect_err("ordinary cancellation cannot answer a tool approval");
            assert_eq!(response.0, StatusCode::CONFLICT);
            assert!(PendingUserActions::global().is_pending(&id));
            drop(approval);

            let secret = PendingUserActions::global().park(
                Some(&session),
                None,
                UserActionRequest::Secrets(secret_request()),
            );
            let secret_id = secret.id().to_string();
            let response = respond(
                state,
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session,
                    id: secret_id.clone(),
                    data: None,
                    declined: false,
                    cancelled: true,
                },
            )
            .await
            .expect_err("ordinary cancellation cannot answer a secret request");
            assert_eq!(response.0, StatusCode::CONFLICT);
            assert!(PendingUserActions::global().is_pending(&secret_id));
            drop(secret);
        }

        #[tokio::test]
        #[serial]
        async fn persistence_failure_does_not_deliver_or_publish_an_answer() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = state
                .session_manager()
                .create_session(
                    root.path().to_path_buf(),
                    "Synthetic persistence failure".into(),
                    biorouter::session::session_manager::SessionType::User,
                )
                .await
                .unwrap()
                .id;
            let (id, waiter) = wait_for_ordinary_card(&session).await;
            let mut events = biorouter::session_events::subscribe(&session);
            state.session_manager().close().await;

            let failure = respond(
                state,
                proven_headers(),
                ElicitationResponseRequest {
                    session_id: session,
                    id,
                    data: Some(serde_json::json!({"cohort":"must-not-deliver"})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("closed persistence must refuse delivery");
            assert_eq!(failure.0, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(failure.1["status"], "persistence_failed");
            let waiter_result = tokio::time::timeout(std::time::Duration::from_secs(10), waiter)
                .await
                .expect("persistence failure must settle the live waiter without an answer")
                .unwrap();
            assert!(
                waiter_result.is_err() || waiter_result.as_ref().is_ok_and(Option::is_none),
                "persistence failure must not deliver an answer"
            );
            assert!(
                events.try_recv().is_err(),
                "failed persistence publishes no events"
            );
        }

        #[tokio::test]
        #[serial]
        async fn ordinary_elicitation_rejects_unproven_wrong_shapes_and_oversized_data() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let root = tempfile::tempdir().unwrap();
            let _env = crate::test_sandbox::relocate_path_root(root.path());
            let state = AppState::new().await.unwrap();
            let session = format!("ordinary-shape-{}", uuid::Uuid::new_v4());
            let id = "synthetic-request";
            let mut headers = HeaderMap::new();
            let unproven = respond(
                Arc::clone(&state),
                headers.clone(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: id.into(),
                    data: Some(serde_json::json!({})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("ordinary response requires proof");
            assert_eq!(unproven.0, StatusCode::FORBIDDEN);

            headers = proven_headers();
            let wrong_shape = respond(
                Arc::clone(&state),
                headers.clone(),
                ElicitationResponseRequest {
                    session_id: session.clone(),
                    id: id.into(),
                    data: Some(serde_json::json!("scalar")),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("ordinary response data must be an object");
            assert_eq!(wrong_shape.0, StatusCode::BAD_REQUEST);

            // One question has one ending.
            for (data, declined, cancelled) in [
                (None, false, false),
                (None, true, true),
                (Some(serde_json::json!({})), true, false),
            ] {
                let refused = respond(
                    Arc::clone(&state),
                    headers.clone(),
                    ElicitationResponseRequest {
                        session_id: session.clone(),
                        id: id.into(),
                        data,
                        declined,
                        cancelled,
                    },
                )
                .await
                .expect_err("a request that says two things, or none, is refused");
                assert_eq!(refused.0, StatusCode::BAD_REQUEST);
            }

            let oversized = respond(
                state,
                headers,
                ElicitationResponseRequest {
                    session_id: session,
                    id: id.into(),
                    data: Some(serde_json::json!({"answer":"x".repeat(16 * 1024 + 1)})),
                    declined: false,
                    cancelled: false,
                },
            )
            .await
            .expect_err("ordinary response data has a 16 KiB bound");
            assert_eq!(oversized.0, StatusCode::BAD_REQUEST);
        }
    }

    /// Issue #117. The credential card, over the wire.
    ///
    /// These are the assertions the feature's security argument rests on, and
    /// none of them can be made from inside `biorouter`: only here do a request
    /// body, an auth header and a response body exist at once.
    mod secrets_tests {
        use super::*;
        use crate::routes::session::diverge_tests::{
            install_test_user_action_key, TEST_USER_ACTION_KEY,
        };
        use axum::{body::Body, http::Request};
        use biorouter::extension_install::ExtensionDestination;
        use biorouter::extension_install::{park_credentials, BrxtEnvVar, CredentialSpec};
        use biorouter::pending_user_action::PendingUserActions;
        use serial_test::serial;
        use tower::ServiceExt;

        fn var(key: &str, required: bool, secret: bool) -> BrxtEnvVar {
            BrxtEnvVar {
                key: key.to_string(),
                required,
                auto_propagate: false,
                default: None,
                description: String::new(),
                secret,
            }
        }

        fn spec(vars: Vec<BrxtEnvVar>) -> CredentialSpec {
            CredentialSpec {
                destination: ExtensionDestination::ExtensionEnv {
                    extension_name: "spokeagent".to_string(),
                },
                vars,
            }
        }

        fn post(body: Value, user_action: Option<&str>) -> Request<Body> {
            let mut builder = Request::builder()
                .uri("/action-required/secrets")
                .method("POST")
                .header("content-type", "application/json")
                .header("x-secret-key", "test-secret");
            if let Some(key) = user_action {
                builder = builder.header("X-User-Action", key);
            }
            builder.body(Body::from(body.to_string())).unwrap()
        }

        async fn body_of(response: axum::response::Response) -> Value {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        }

        /// The whole point, stated as an assertion: what the user typed goes to
        /// the credential store, and the answer carries the key's NAME.
        #[tokio::test(flavor = "multi_thread")]
        #[serial]
        async fn a_submitted_value_is_never_echoed_back() {
            install_test_user_action_key();
            let app = routes(AppState::new().await.unwrap());

            let parked = park_credentials(
                Some("s-echo"),
                None,
                "Configure".to_string(),
                // Non-secret so the test writes nothing to the machine's
                // credential store; the response shape is identical either way.
                spec(vec![var("OMOP_HOST", true, false)]),
            );
            let id = parked.id().to_string();

            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({
                        "id": id,
                        "values": { "OMOP_HOST": "https://omop.internal.example" },
                    }),
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);

            let body = body_of(response).await;
            assert_eq!(body["status"], "configured");
            assert_eq!(body["configuredKeys"], serde_json::json!(["OMOP_HOST"]));
            let rendered = body.to_string();
            assert!(
                !rendered.contains("omop.internal.example"),
                "the response echoed the submitted value back: {rendered}"
            );

            let (outcome, settings) = parked.wait(std::time::Duration::from_secs(5), None).await;
            assert!(outcome.is_allowed());
            // The non-secret setting reaches the install out of band — never
            // through the conversation transport, and never through the model.
            assert_eq!(
                settings.get("OMOP_HOST").map(String::as_str),
                Some("https://omop.internal.example")
            );
        }

        /// DR-16. The model reaches this daemon over the same HTTP with the same
        /// secret key, so without the proof-of-user header it could satisfy its
        /// own credential card and drive the install past the one step that
        /// exists to involve a person.
        #[tokio::test(flavor = "multi_thread")]
        #[serial]
        async fn a_request_without_the_proof_of_user_header_is_refused() {
            install_test_user_action_key();
            let app = routes(AppState::new().await.unwrap());

            let parked = park_credentials(
                Some("s-unproven"),
                None,
                "Configure".to_string(),
                spec(vec![var("OMOP_HOST", true, false)]),
            );
            let id = parked.id().to_string();

            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({ "id": id, "values": { "OMOP_HOST": "x" } }),
                    None,
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);

            let error = body_of(response).await["error"]
                .as_str()
                .unwrap()
                .to_string();
            // ⚠ The refusal is read by a MODEL. It must not send it back to ask
            // the user for the value in chat, which is the exact failure #117
            // exists to end.
            let lowered = error.to_lowercase();
            assert!(
                !lowered.contains("ask the user for the value") && !lowered.contains("paste"),
                "the refusal invited a chat answer: {error}"
            );
            assert!(lowered.contains("do not retry"));

            assert!(
                PendingUserActions::global().is_pending(&id),
                "a refused submission must leave the install parked"
            );
            drop(parked);
        }

        /// BR-62's property on the credential path: two installs in flight
        /// cannot answer each other, and a replayed answer lands nowhere.
        #[tokio::test(flavor = "multi_thread")]
        #[serial]
        async fn one_dialog_cannot_satisfy_another_installs_request() {
            install_test_user_action_key();
            let app = routes(AppState::new().await.unwrap());

            let first = park_credentials(
                Some("s-one"),
                None,
                "One".to_string(),
                spec(vec![var("ONE_HOST", true, false)]),
            );
            let second = park_credentials(
                Some("s-two"),
                None,
                "Two".to_string(),
                spec(vec![var("TWO_HOST", true, false)]),
            );
            let (id_one, id_two) = (first.id().to_string(), second.id().to_string());

            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({ "id": id_one, "values": { "ONE_HOST": "a" } }),
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(body_of(response).await["status"], "configured");
            assert!(
                PendingUserActions::global().is_pending(&id_two),
                "answering one install released another"
            );

            // A replay of the same id is a no-op, not a second grant, and it
            // does not fall through onto whatever is parked now.
            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({ "id": id_one, "values": { "ONE_HOST": "b" } }),
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(body_of(response).await["status"], "unknown");
            assert!(PendingUserActions::global().is_pending(&id_two));

            let (outcome, _) = first.wait(std::time::Duration::from_secs(5), None).await;
            assert!(outcome.is_allowed());
            drop(second);
        }

        /// A typo is not a rollback: an empty required field leaves the dialog
        /// open and the install parked, and says which field.
        #[tokio::test(flavor = "multi_thread")]
        #[serial]
        async fn an_empty_required_field_leaves_the_dialog_open() {
            install_test_user_action_key();
            let app = routes(AppState::new().await.unwrap());

            let parked = park_credentials(
                Some("s-empty"),
                None,
                "Configure".to_string(),
                spec(vec![var("OMOP_HOST", true, false)]),
            );
            let id = parked.id().to_string();

            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({ "id": id, "values": { "OMOP_HOST": "   " } }),
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            let body = body_of(response).await;
            assert_eq!(body["status"], "incomplete");
            assert_eq!(body["missing"], serde_json::json!(["OMOP_HOST"]));
            assert!(PendingUserActions::global().is_pending(&id));
            drop(parked);
        }

        /// Cancel is a first-class result, and it releases the install so it can
        /// roll back rather than leaving it parked until the TTL.
        #[tokio::test(flavor = "multi_thread")]
        #[serial]
        async fn cancelling_releases_the_install() {
            install_test_user_action_key();
            let app = routes(AppState::new().await.unwrap());

            let parked = park_credentials(
                Some("s-cancel"),
                None,
                "Configure".to_string(),
                spec(vec![var("OMOP_HOST", true, false)]),
            );
            let id = parked.id().to_string();

            let response = app
                .clone()
                .oneshot(post(
                    serde_json::json!({ "id": id, "cancelled": true }),
                    Some(TEST_USER_ACTION_KEY),
                ))
                .await
                .unwrap();
            assert_eq!(body_of(response).await["status"], "cancelled");

            let (outcome, _) = parked.wait(std::time::Duration::from_secs(5), None).await;
            assert!(!outcome.is_allowed());
        }

        /// The redacting `Debug` impl, asserted rather than assumed: a derive
        /// here would put a passcode into any log line that formatted the body.
        #[test]
        fn the_request_debug_impl_names_keys_and_never_values() {
            let request: SubmitSecretsRequest = serde_json::from_value(serde_json::json!({
                "id": "card-1",
                "values": { "SPOKEAGENT_PASSCODE": "hunter2" },
            }))
            .unwrap();
            let rendered = format!("{request:?}");
            assert!(rendered.contains("SPOKEAGENT_PASSCODE"));
            assert!(
                !rendered.contains("hunter2"),
                "the request Debug impl leaked a value: {rendered}"
            );
        }
    }
}
