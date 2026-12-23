use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::routing::get;
use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use biorouter::session::session_manager::CrewContextRefusal;
use biorouter::workflow::service;
use biorouter::workflow::validate_workflow::validate_workflow_template_from_content;
use biorouter::workflow::Workflow;
use biorouter::{slash_commands, workflow_deeplink};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_path_to_error::deserialize as deserialize_with_path;
use utoipa::ToSchema;

fn format_json_rejection_message(rejection: &JsonRejection) -> String {
    match rejection {
        JsonRejection::JsonDataError(err) => {
            format!("Request body validation failed: {}", clean_data_error(err))
        }
        JsonRejection::JsonSyntaxError(err) => format!("Invalid JSON payload: {}", err.body_text()),
        JsonRejection::MissingJsonContentType(err) => err.body_text(),
        JsonRejection::BytesRejection(err) => err.body_text(),
        _ => rejection.body_text(),
    }
}

fn clean_data_error(err: &axum::extract::rejection::JsonDataError) -> String {
    let message = err.body_text();
    message
        .strip_prefix("Failed to deserialize the JSON body into the target type: ")
        .map(|s| s.to_string())
        .unwrap_or_else(|| message.to_string())
}

use crate::routes::errors::ErrorResponse;
use crate::routes::workflow_utils::{
    get_all_workflows_manifests, get_workflow_file_path_by_id, short_id_from_path,
    validate_workflow, WorkflowManifest, WorkflowValidationError,
};
use crate::state::AppState;

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateWorkflowRequest {
    session_id: String,
    #[serde(default)]
    author: Option<AuthorRequest>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AuthorRequest {
    #[serde(default)]
    contact: Option<String>,
    #[serde(default)]
    metadata: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CreateWorkflowResponse {
    workflow: Option<Workflow>,
    error: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct EncodeWorkflowRequest {
    workflow: Workflow,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct EncodeWorkflowResponse {
    deeplink: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DecodeWorkflowRequest {
    deeplink: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DecodeWorkflowResponse {
    workflow: Workflow,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ScanWorkflowRequest {
    workflow: Workflow,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ScanWorkflowResponse {
    has_security_warnings: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveWorkflowRequest {
    workflow: Workflow,
    id: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SaveWorkflowResponse {
    id: String,
}
#[derive(Debug, Deserialize, ToSchema)]
pub struct ParseWorkflowRequest {
    pub content: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ParseWorkflowResponse {
    pub workflow: Workflow,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeleteWorkflowRequest {
    id: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ListWorkflowResponse {
    manifests: Vec<WorkflowManifest>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ScheduleWorkflowRequest {
    id: String,
    cron_schedule: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetSlashCommandRequest {
    id: String,
    slash_command: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct WorkflowToYamlRequest {
    workflow: Workflow,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowToYamlResponse {
    yaml: String,
}

#[utoipa::path(
    post,
    path = "/workflows/create",
    request_body = CreateWorkflowRequest,
    responses(
        (status = 200, description = "Workflow created successfully. Its `knowledge_bases` names \
                                      only the bases this caller may open", body = CreateWorkflowResponse),
        (status = 400, description = "Bad request"),
        (status = 403, description = "Refused by a privacy boundary: `session_id` names a chat \
                                      this caller may not reach, answered with the same refusal, \
                                      word for word, that `GET /sessions/{session_id}` gives \
                                      (body = plain text). Or, to a caller that may reach it, \
                                      refused because a Crew grant restricts the chat: nothing \
                                      was read or generated, and the body is the plain sentence \
                                      saying why"),
        (status = 412, description = "Precondition failed - Agent not available"),
        (status = 500, description = "Internal server error")
    ),
    tag = "Workflow Management"
)]
async fn create_workflow(
    State(state): State<Arc<AppState>>,
    // Before `Json`, which consumes the body and must be last.
    headers: axum::http::HeaderMap,
    Json(request): Json<CreateWorkflowRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // Issue #56, QA 2026-09-10 (F0's sweep). This loads the named chat's WHOLE
    // transcript and hands back a workflow a model wrote from it — the
    // transcript again, summarised — so it asks the read's gate first, before
    // the chat is loaded or an agent is built for it.
    if let Err(refusal) = crate::routes::session_reach::session_reach(
        state.session_manager(),
        &request.session_id,
        &headers,
    )
    .await
    {
        return refusal.into_response();
    }
    // Crew. A workflow made from this chat is its transcript again, rewritten by
    // a model, and it outlives the grant: it is saved, shared and run in chats no
    // grant scopes. So a Crew chat is refused as its export and its copy are,
    // before the chat is loaded or an agent is built for it, so nothing of the
    // channel's context reaches the generator. After the reach gate, which keeps
    // a Crew chat's standing from a caller without the person's proof.
    if let Err(error) = service::refuse_crew_source(&request.session_id).await {
        return match error.downcast_ref::<CrewContextRefusal>() {
            Some(refusal) => {
                tracing::info!(
                    session_id = %request.session_id,
                    "Refused to make a workflow from a chat a Crew grant restricts; nothing was read"
                );
                (StatusCode::FORBIDDEN, refusal.to_string()).into_response()
            }
            None => {
                tracing::error!(
                    session_id = %request.session_id,
                    %error,
                    "Couldn't open the Crew registry to check a workflow's source; nothing was read"
                );
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        };
    }
    let caller = crate::routes::session_reach::http_caller(&headers).await;
    match workflow_from_session(&state, request).await {
        Ok(Json(mut response)) => {
            // The enrichment records the chat's visible knowledge bases, which
            // can include a private base even for a public chat. Named only as
            // far as this caller may open them — the rule `GET
            // /knowledge/active` applies to the same list.
            if let Some(bases) = response
                .workflow
                .as_mut()
                .and_then(|workflow| workflow.knowledge_bases.as_mut())
            {
                let root = state.knowledge_service.root();
                bases
                    .visible
                    .retain(|id| caller.reach_knowledge_base(root, id).is_ok());
                if bases
                    .default
                    .as_deref()
                    .is_some_and(|id| caller.reach_knowledge_base(root, id).is_err())
                {
                    bases.default = None;
                }
            }
            Json(response).into_response()
        }
        Err(status) => status.into_response(),
    }
}

/// The body of [`create_workflow`], once the caller may address the chat.
async fn workflow_from_session(
    state: &Arc<AppState>,
    request: CreateWorkflowRequest,
) -> Result<Json<CreateWorkflowResponse>, StatusCode> {
    tracing::info!(
        "Workflow creation request received for session_id: {}",
        request.session_id
    );

    let session = match state
        .session_manager()
        .get_session(&request.session_id, true)
        .await
    {
        Ok(session) => session,
        Err(e) => {
            tracing::error!("Failed to get session: {}", e);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    let conversation = match session.conversation {
        Some(conversation) => conversation,
        None => {
            let error_message = "Session has no conversation".to_string();
            let error_response = CreateWorkflowResponse {
                workflow: None,
                error: Some(error_message),
            };
            return Ok(Json(error_response));
        }
    };

    let agent = state
        .get_agent_for_route(request.session_id.clone())
        .await?;

    let workflow_result = agent
        .create_workflow_for_session(conversation, Some(&request.session_id))
        .await;

    match workflow_result {
        Ok(mut workflow) => {
            // Issue: the ONE enrichment. This block used to be inline here, and
            // the CLI's copy of the same flow had no equivalent — same
            // conversation, same generator, two different documents. Both
            // surfaces now call `service::apply_session_enrichment`.
            let enrichment = match service::session_enrichment(
                agent.as_ref(),
                &state.knowledge_service,
                &request.session_id,
                request.author.map(|author| biorouter::workflow::Author {
                    contact: author.contact,
                    metadata: author.metadata,
                }),
            )
            .await
            {
                Ok(enrichment) => enrichment,
                Err(err) => {
                    tracing::error!(
                        "Failed to enrich the generated workflow: {}",
                        biorouter::logging::error_kind(&err)
                    );
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                }
            };
            service::apply_session_enrichment(&mut workflow, enrichment);

            Ok(Json(CreateWorkflowResponse {
                workflow: Some(workflow),
                error: None,
            }))
        }
        Err(e) => {
            tracing::error!(
                "Failed to create a workflow: {}",
                biorouter::logging::error_kind(&e)
            );
            let error_response = CreateWorkflowResponse {
                workflow: None,
                error: Some(format!("Failed to create workflow: {}", e)),
            };
            Ok(Json(error_response))
        }
    }
}

#[utoipa::path(
    post,
    path = "/workflows/encode",
    request_body = EncodeWorkflowRequest,
    responses(
        (status = 200, description = "Workflow encoded successfully", body = EncodeWorkflowResponse),
        (status = 400, description = "Bad request")
    ),
    tag = "Workflow Management"
)]
async fn encode_workflow(
    Json(request): Json<EncodeWorkflowRequest>,
) -> Result<Json<EncodeWorkflowResponse>, StatusCode> {
    match workflow_deeplink::encode(&request.workflow) {
        Ok(encoded) => Ok(Json(EncodeWorkflowResponse { deeplink: encoded })),
        Err(err) => {
            tracing::error!(
                "Failed to encode workflow: {}",
                biorouter::logging::json_error(&err)
            );
            Err(StatusCode::BAD_REQUEST)
        }
    }
}

#[utoipa::path(
    post,
    path = "/workflows/decode",
    request_body = DecodeWorkflowRequest,
    responses(
        (status = 200, description = "Workflow decoded successfully", body = DecodeWorkflowResponse),
        (status = 400, description = "Bad request")
    ),
    tag = "Workflow Management"
)]
async fn decode_workflow(
    Json(request): Json<DecodeWorkflowRequest>,
) -> Result<Json<DecodeWorkflowResponse>, StatusCode> {
    match workflow_deeplink::decode(&request.deeplink) {
        Ok(workflow) => match validate_workflow(&workflow) {
            Ok(_) => Ok(Json(DecodeWorkflowResponse { workflow })),
            Err(WorkflowValidationError { status, .. }) => Err(status),
        },
        Err(_) => {
            // Its text can quote the workflow in the link.
            tracing::error!("Failed to decode a workflow deeplink");
            Err(StatusCode::BAD_REQUEST)
        }
    }
}

#[utoipa::path(
    post,
    path = "/workflows/scan",
    request_body = ScanWorkflowRequest,
    responses(
        (status = 200, description = "Workflow scanned successfully", body = ScanWorkflowResponse),
    ),
    tag = "Workflow Management"
)]
async fn scan_workflow(
    Json(request): Json<ScanWorkflowRequest>,
) -> Result<Json<ScanWorkflowResponse>, StatusCode> {
    let has_security_warnings = request.workflow.check_for_security_warnings();

    Ok(Json(ScanWorkflowResponse {
        has_security_warnings,
    }))
}

#[utoipa::path(
    get,
    path = "/workflows/list",
    responses(
        (status = 200, description = "Get workflow list successfully", body = ListWorkflowResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 500, description = "Internal server error")
    ),
    tag = "Workflow Management"
)]
async fn list_workflows(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ListWorkflowResponse>, StatusCode> {
    let mut manifests = get_all_workflows_manifests().unwrap_or_default();

    let scheduler = state.scheduler();
    let scheduled_jobs = scheduler.list_scheduled_jobs().await;
    let schedule_map: HashMap<_, _> = scheduled_jobs
        .into_iter()
        .map(|j| (PathBuf::from(j.source), j.cron))
        .collect();

    let all_commands = slash_commands::list_commands();
    let slash_map: HashMap<_, _> = all_commands
        .into_iter()
        .map(|sc| (PathBuf::from(sc.workflow_path), sc.command))
        .collect();

    service::attach_bindings(&mut manifests, &schedule_map, &slash_map);

    Ok(Json(ListWorkflowResponse { manifests }))
}

#[utoipa::path(
    post,
    path = "/workflows/delete",
    request_body = DeleteWorkflowRequest,
    responses(
        (status = 204, description = "Workflow deleted successfully"),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 403, description = "A matching schedule does private work outside this caller's reach. Nothing was changed"),
        (status = 404, description = "Workflow not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "Workflow Management"
)]
async fn delete_workflow(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<DeleteWorkflowRequest>,
) -> Result<StatusCode, axum::response::Response> {
    use axum::response::IntoResponse;

    let delete_error = |err: anyhow::Error| {
        tracing::error!(
            "Failed to delete workflow {}: {}",
            request.id,
            biorouter::logging::error_kind(&err)
        );
        if err.to_string().contains("not found") {
            StatusCode::NOT_FOUND.into_response()
        } else {
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    };
    let scheduler = state.scheduler();
    let deletion = service::prepare_delete(&request.id, scheduler.as_ref())
        .await
        .map_err(&delete_error)?;
    for job in deletion.schedules() {
        crate::routes::session_reach::schedule_reach(state.session_manager(), Some(job), &headers)
            .await
            .map_err(IntoResponse::into_response)?;
    }
    deletion
        .execute(scheduler.as_ref())
        .await
        .map(|_| StatusCode::NO_CONTENT)
        .map_err(delete_error)
}

#[utoipa::path(
    post,
    path = "/workflows/schedule",
    request_body = ScheduleWorkflowRequest,
    responses(
        (status = 200, description = "Workflow scheduled successfully"),
        (status = 403, description = "The schedule this would create, re-time or remove does \
                                      private work — its runs use a private model, or it was \
                                      created from or is running in a chat this caller could not \
                                      open — and the request carried neither the user-action proof \
                                      nor a private capability. Plain text; nothing was changed"),
        (status = 404, description = "Workflow not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "Workflow Management"
)]
async fn schedule_workflow(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<ScheduleWorkflowRequest>,
) -> Result<StatusCode, axum::response::Response> {
    use axum::response::IntoResponse;
    let file_path = match get_workflow_file_path_by_id(&request.id) {
        Ok(path) => path,
        Err(err) => return Err(err.status.into_response()),
    };

    let scheduler = state.scheduler();
    // Issue #56: the same scheduler `POST /schedule/create`, `PUT
    // /schedule/{id}` and `DELETE /schedule/delete/{id}` reach, by a workflow's
    // id instead of a schedule's — so it asks the question they ask, or a caller
    // refused there re-issues the request one URL over. The schedule it is asked
    // about is the one `Scheduler::schedule_workflow` will act on: the existing
    // job for this workflow file when there is one, and otherwise the job it
    // would add, which names no chat and so runs on the configured default.
    let source = file_path.to_string_lossy().to_string();
    let target = scheduler
        .list_scheduled_jobs()
        .await
        .into_iter()
        .find(|job| job.source == source)
        .unwrap_or_else(|| biorouter::scheduler::ScheduledJob {
            id: request.id.clone(),
            source: source.clone(),
            cron: request.cron_schedule.clone().unwrap_or_default(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        });
    let admission = crate::routes::session_reach::schedule_reach(
        state.session_manager(),
        Some(&target),
        &headers,
    )
    .await
    .map_err(IntoResponse::into_response)?;

    // `_armed`: an add or a re-time records this caller's standing, which the
    // schedule's runs are later held to (`ScheduledJob::armed_with_private_reach`).
    match scheduler
        .schedule_workflow_armed(file_path, request.cron_schedule, admission.private_reach)
        .await
    {
        Ok(_) => Ok(StatusCode::OK),
        Err(e) => {
            tracing::error!("Failed to schedule workflow: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

#[utoipa::path(
    post,
    path = "/workflows/slash-command",
    request_body = SetSlashCommandRequest,
    responses(
        (status = 200, description = "Slash command set successfully"),
        (status = 400, description = "Invalid or reserved command", body = String),
        (status = 404, description = "Workflow not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "Workflow Management"
)]
async fn set_workflow_slash_command(
    Json(request): Json<SetSlashCommandRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    let file_path = match get_workflow_file_path_by_id(&request.id) {
        Ok(path) => path,
        Err(err) => return Err((err.status, err.message)),
    };

    match slash_commands::set_workflow_slash_command(file_path, request.slash_command) {
        Ok(_) => Ok(StatusCode::OK),
        Err(e) => {
            let status = if e
                .downcast_ref::<slash_commands::InvalidWorkflowCommand>()
                .is_some()
            {
                StatusCode::BAD_REQUEST
            } else {
                tracing::error!(
                    "Failed to set slash command: {}",
                    biorouter::logging::error_kind(&e)
                );
                StatusCode::INTERNAL_SERVER_ERROR
            };
            Err((status, e.to_string()))
        }
    }
}

#[utoipa::path(
    post,
    path = "/workflows/save",
    request_body = SaveWorkflowRequest,
    responses(
        (status = 204, description = "Workflow saved to file successfully", body = SaveWorkflowResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API key"),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "Workflow Management"
)]
async fn save_workflow(
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Json<SaveWorkflowResponse>, ErrorResponse> {
    let Json(raw_json) = payload.map_err(json_rejection_to_error_response)?;
    let request = deserialize_save_workflow_request(raw_json)?;
    let has_security_warnings = request.workflow.check_for_security_warnings();
    if has_security_warnings {
        return Err(ErrorResponse {
            message: "This workflow contains hidden characters that could be malicious. Please remove them before trying to save.".to_string(),
            status: StatusCode::BAD_REQUEST,
        });
    }
    ensure_workflow_valid(&request.workflow)?;

    let target = match request.id.as_ref() {
        Some(id) => service::SaveTarget::ExistingId(id.clone()),
        None => service::SaveTarget::Library,
    };

    match service::save(&request.workflow, target) {
        Ok(save_file_path) => Ok(Json(SaveWorkflowResponse {
            id: short_id_from_path(&save_file_path.display().to_string()),
        })),
        Err(e) => Err(ErrorResponse {
            message: e.to_string(),
            status: StatusCode::INTERNAL_SERVER_ERROR,
        }),
    }
}

fn json_rejection_to_error_response(rejection: JsonRejection) -> ErrorResponse {
    ErrorResponse {
        message: format_json_rejection_message(&rejection),
        status: StatusCode::BAD_REQUEST,
    }
}

fn ensure_workflow_valid(workflow: &Workflow) -> Result<(), ErrorResponse> {
    if let Err(err) = validate_workflow(workflow) {
        return Err(ErrorResponse {
            message: err.message,
            status: err.status,
        });
    }
    Ok(())
}

fn deserialize_save_workflow_request(value: Value) -> Result<SaveWorkflowRequest, ErrorResponse> {
    let payload = value.to_string();
    let mut deserializer = serde_json::Deserializer::from_str(&payload);
    let result: Result<SaveWorkflowRequest, _> = deserialize_with_path(&mut deserializer);
    result.map_err(|err| {
        let path = err.path().to_string();
        let inner = err.into_inner();
        let message = if path.is_empty() {
            format!("Save workflow validation failed: {}", inner)
        } else {
            format!(
                "save workflow validation failed at {}: {}",
                path.trim_start_matches('.'),
                inner
            )
        };
        ErrorResponse {
            message,
            status: StatusCode::BAD_REQUEST,
        }
    })
}

#[utoipa::path(
    post,
    path = "/workflows/parse",
    request_body = ParseWorkflowRequest,
    responses(
        (status = 200, description = "Workflow parsed successfully", body = ParseWorkflowResponse),
        (status = 400, description = "Bad request - Invalid workflow format", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "Workflow Management"
)]
async fn parse_workflow(
    Json(request): Json<ParseWorkflowRequest>,
) -> Result<Json<ParseWorkflowResponse>, ErrorResponse> {
    let workflow =
        validate_workflow_template_from_content(&request.content, None).map_err(|e| {
            ErrorResponse {
                message: format!("Invalid workflow format: {}", e),
                status: StatusCode::BAD_REQUEST,
            }
        })?;

    Ok(Json(ParseWorkflowResponse { workflow }))
}

#[utoipa::path(
    post,
    path = "/workflows/to-yaml",
    request_body = WorkflowToYamlRequest,
    responses(
        (status = 200, description = "Workflow converted to YAML successfully", body = WorkflowToYamlResponse),
        (status = 400, description = "Bad request - Failed to convert workflow to YAML", body = ErrorResponse),
    ),
    tag = "Workflow Management"
)]
async fn workflow_to_yaml(
    Json(request): Json<WorkflowToYamlRequest>,
) -> Result<Json<WorkflowToYamlResponse>, ErrorResponse> {
    let yaml = request.workflow.to_yaml().map_err(|e| ErrorResponse {
        message: format!("Failed to convert workflow to YAML: {}", e),
        status: StatusCode::BAD_REQUEST,
    })?;

    Ok(Json(WorkflowToYamlResponse { yaml }))
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/workflows/create", post(create_workflow))
        .route("/workflows/encode", post(encode_workflow))
        .route("/workflows/decode", post(decode_workflow))
        .route("/workflows/scan", post(scan_workflow))
        .route("/workflows/list", get(list_workflows))
        .route("/workflows/delete", post(delete_workflow))
        .route("/workflows/schedule", post(schedule_workflow))
        .route("/workflows/slash-command", post(set_workflow_slash_command))
        .route("/workflows/save", post(save_workflow))
        .route("/workflows/parse", post(parse_workflow))
        .route("/workflows/to-yaml", post(workflow_to_yaml))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::workflow::Workflow;

    async fn wave3_workflow_state() -> Arc<AppState> {
        use biorouter::execution::manager::AgentManager;

        let mut state = AppState::new().await.unwrap();
        // The global manager's cron worker may belong to an earlier test's dropped runtime.
        let manager = AgentManager::new(
            Arc::new(biorouter::session::SessionManager::instance()),
            biorouter::scheduler::get_default_scheduler_storage_path().unwrap(),
            AgentManager::shared_config_root().to_path_buf(),
            None,
        )
        .await
        .unwrap();
        Arc::make_mut(&mut state).agent_manager = Arc::new(manager);
        state
    }

    fn wave3_scheduled_job(
        id: String,
        source: &std::path::Path,
    ) -> biorouter::scheduler::ScheduledJob {
        biorouter::scheduler::ScheduledJob {
            id,
            source: source.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        }
    }

    async fn wave3_delete_request(
        state: Arc<AppState>,
        id: &str,
        proof: bool,
    ) -> axum::response::Response {
        use crate::routes::session::diverge_tests::TEST_USER_ACTION_KEY;
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let mut request = Request::builder()
            .method("POST")
            .uri("/workflows/delete")
            .header("content-type", "application/json");
        if proof {
            request = request.header("X-User-Action", TEST_USER_ACTION_KEY);
        }
        routes(state)
            .oneshot(
                request
                    .body(Body::from(serde_json::json!({"id": id}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wave3_workflow_delete_removes_matching_future_schedules_and_preserves_other_files() {
        use crate::routes::session::diverge_tests::install_test_user_action_key;
        use biorouter::scheduler::{get_default_scheduler_storage_path, ScheduledJob, Scheduler};

        install_test_user_action_key();
        let state = wave3_workflow_state().await;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let workflow = Workflow::builder()
            .title(format!("Delete schedule fixture {suffix}"))
            .description("Synthetic workflow deletion")
            .prompt("Synthetic fixture")
            .build()
            .unwrap();
        let saved = service::save(&workflow, service::SaveTarget::Library).unwrap();
        let id = service::short_id_from_path(saved.to_string_lossy().as_ref());
        assert_eq!(service::resolve_id(&id).unwrap(), saved);
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join(saved.file_name().unwrap());
        std::fs::copy(&saved, &other).unwrap();
        let alias = saved
            .parent()
            .unwrap()
            .join("..")
            .join(saved.parent().unwrap().file_name().unwrap())
            .join(saved.file_name().unwrap());
        let target_ids = [
            format!("delete-target-{suffix}"),
            format!("delete-alias-{suffix}"),
        ];
        let other_id = format!("delete-other-{suffix}");
        let scheduler = state.scheduler();
        for (job_id, source) in [
            (target_ids[0].clone(), saved.as_path()),
            (target_ids[1].clone(), alias.as_path()),
            (other_id.clone(), other.as_path()),
        ] {
            scheduler
                .add_scheduled_job(wave3_scheduled_job(job_id, source), false)
                .await
                .unwrap();
        }
        let before = scheduler.list_scheduled_jobs().await;
        assert!(target_ids
            .iter()
            .all(|id| before.iter().any(|job| &job.id == id)));

        let response = wave3_delete_request(state.clone(), &id, true).await;
        let status = response.status();
        let remaining = scheduler.list_scheduled_jobs().await;
        let storage = get_default_scheduler_storage_path().unwrap();
        let persisted: Vec<ScheduledJob> =
            serde_json::from_slice(&std::fs::read(&storage).unwrap()).unwrap();
        let reloaded = Scheduler::new(
            storage,
            Arc::new(biorouter::session::SessionManager::instance()),
        )
        .await
        .unwrap();
        let after_reload = reloaded.list_scheduled_jobs().await;
        let source_removed = !saved.exists();
        let other_preserved = other.exists();
        for job_id in target_ids.iter().chain(std::iter::once(&other_id)) {
            let _ = scheduler.remove_scheduled_job(job_id, false).await;
        }
        let _ = std::fs::remove_file(&saved);
        service::invalidate();

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(source_removed);
        assert!(
            other_preserved,
            "a different workflow with the same filename must survive"
        );
        for list in [&remaining, &persisted, &after_reload] {
            assert!(
                target_ids
                    .iter()
                    .all(|id| list.iter().all(|job| &job.id != id)),
                "deleted workflow retained a future registration: {list:?}"
            );
            assert!(list.iter().any(|job| job.id == other_id));
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wave3_workflow_delete_refuses_a_private_schedule_before_mutation() {
        use crate::routes::session::diverge_tests::install_test_user_action_key;
        use biorouter::model::ModelConfig;
        use biorouter::privacy::SessionClassification;
        use biorouter::session::SessionType;

        install_test_user_action_key();
        assert!(biorouter::privacy::privacy_tiers_enabled());
        let state = wave3_workflow_state().await;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let workflow = Workflow::builder()
            .title(format!("Private deletion fixture {suffix}"))
            .description("Synthetic private schedule deletion")
            .prompt("Synthetic fixture")
            .build()
            .unwrap();
        let saved = service::save(&workflow, service::SaveTarget::Library).unwrap();
        let id = service::short_id_from_path(saved.to_string_lossy().as_ref());
        let creator = state
            .session_manager()
            .create_session(
                saved.parent().unwrap().to_path_buf(),
                "Synthetic private schedule creator".to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        state
            .session_manager()
            .update(&creator.id)
            .provider_name("versa_azure")
            .model_config(ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(
                SessionClassification::Private,
                "synthetic scheduler fixture",
            )
            .apply()
            .await
            .unwrap();
        let job_id = format!("private-delete-{suffix}");
        let mut job = wave3_scheduled_job(job_id.clone(), &saved);
        job.creator_session_id = Some(creator.id.clone());
        let scheduler = state.scheduler();
        scheduler.add_scheduled_job(job, false).await.unwrap();

        let response = wave3_delete_request(state.clone(), &id, false).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let source_preserved = saved.exists();
        let job_preserved = scheduler
            .list_scheduled_jobs()
            .await
            .iter()
            .any(|job| job.id == job_id);
        let _ = scheduler.remove_scheduled_job(&job_id, false).await;
        let _ = std::fs::remove_file(&saved);
        service::invalidate();
        state
            .session_manager()
            .delete_session(&creator.id)
            .await
            .unwrap();

        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        assert!(
            source_preserved,
            "refusal must precede deleting the source file"
        );
        assert!(
            job_preserved,
            "refusal must precede removing future registrations"
        );
    }

    #[tokio::test]
    async fn test_decode_and_encode_workflow() {
        let original_workflow = Workflow::builder()
            .title("Test Workflow")
            .description("A test workflow")
            .instructions("Test instructions")
            .build()
            .unwrap();
        let encoded = workflow_deeplink::encode(&original_workflow).unwrap();

        let request = DecodeWorkflowRequest {
            deeplink: encoded.clone(),
        };
        let response = decode_workflow(Json(request)).await;

        assert!(response.is_ok());
        let decoded = response.unwrap().0.workflow;
        assert_eq!(decoded.title, original_workflow.title);
        assert_eq!(decoded.description, original_workflow.description);
        assert_eq!(decoded.instructions, original_workflow.instructions);

        let encode_request = EncodeWorkflowRequest { workflow: decoded };
        let encode_response = encode_workflow(Json(encode_request)).await;

        assert!(encode_response.is_ok());
        let encoded_again = encode_response.unwrap().0.deeplink;
        assert!(!encoded_again.is_empty());
        assert_eq!(encoded, encoded_again);
    }

    /// A save reads its workflow from the JSON body, not from a file, so the
    /// misplaced-key refusal has to come from `Workflow`'s own `Deserialize`:
    /// a top-level `monitors` is refused with its place, not saved without it.
    #[test]
    fn a_save_with_a_top_level_monitors_key_is_refused_naming_its_place() {
        let refusal = deserialize_save_workflow_request(serde_json::json!({
            "workflow": {
                "title": "Count",
                "description": "Count to thirty",
                "prompt": "Echo the numbers 1 to 30.",
                "monitors": [{"id": "reached-ten", "name": "Reached ten"}]
            }
        }))
        .expect_err("a top-level `monitors` must not be dropped from a saved workflow");
        assert_eq!(refusal.status, StatusCode::BAD_REQUEST);
        assert!(
            refusal.message.starts_with(
                "save workflow validation failed at workflow.monitors: `monitors` is not a \
                 top-level workflow field: monitors go under `decision_settings.monitors`."
            ),
            "{}",
            refusal.message
        );
    }

    /// The refusal of a link, or of a workflow, can quote what the workflow says.
    #[test]
    fn a_refused_workflow_stays_out_of_the_log() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        use biorouter_mcp::test_tracing::{unmarked, unmarked_after};

        let deeplink = URL_SAFE_NO_PAD.encode(r#"{"title": "t", "settings": "zebraword"}"#);
        let decoded = decode_workflow(Json(DecodeWorkflowRequest { deeplink }));
        let refused = unmarked_after(&["Failed to decode a workflow deeplink"], decoded);
        assert_eq!(refused.err(), Some(StatusCode::BAD_REQUEST));

        let workflow = Workflow::from_content(
            "title: t\ndescription: d\nprompt: p\nparameters:\n  - key: zebraword\n    \
             input_type: string\n    requirement: required\n    description: d\n",
        )
        .unwrap();
        let refused = unmarked(&["Workflow validation failed"], || {
            validate_workflow(&workflow)
        });
        let message = refused.err().unwrap().message;
        assert!(message.contains("zebraword"), "{message}");
    }
}
