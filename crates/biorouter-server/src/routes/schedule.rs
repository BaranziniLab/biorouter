use std::sync::Arc;

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::routes::errors::ErrorResponse;
use crate::state::AppState;
use biorouter::scheduler::{ScheduledJob, RUN_CANCELLED_MARKER};

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateScheduleRequest {
    id: String,
    workflow_source: String,
    cron: String,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateScheduleRequest {
    cron: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ListSchedulesResponse {
    jobs: Vec<ScheduledJob>,
}

// Response for the kill endpoint
#[derive(Serialize, utoipa::ToSchema)]
pub struct KillJobResponse {
    message: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InspectJobResponse {
    session_id: Option<String>,
    process_start_time: Option<String>,
    running_duration_seconds: Option<i64>,
}

// Response for the run_now endpoint
#[derive(Serialize, utoipa::ToSchema)]
pub struct RunNowResponse {
    session_id: String,
}

#[derive(Deserialize, utoipa::ToSchema, utoipa::IntoParams)]
pub struct SessionsQuery {
    limit: usize,
}

// Struct for the frontend session list
#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionDisplayInfo {
    id: String,
    name: String,
    created_at: String,
    working_dir: String,
    schedule_id: Option<String>,
    message_count: usize,
    total_tokens: Option<i32>,
    input_tokens: Option<i32>,
    output_tokens: Option<i32>,
    accumulated_total_tokens: Option<i64>,
    accumulated_input_tokens: Option<i64>,
    accumulated_output_tokens: Option<i64>,
}

/// The schedule `id` names, as the scheduler holds it right now — after it has
/// reconciled with `schedule.json` — or `None`.
///
/// Read once, by the route, BEFORE the reach gate and before anything is
/// changed: the gate decides on this job and the route acts on the same id, so
/// the decision and the effect are about one schedule.
async fn named_schedule(state: &AppState, id: &str) -> Option<ScheduledJob> {
    state
        .scheduler()
        .list_scheduled_jobs()
        .await
        .into_iter()
        .find(|job| job.id == id)
}

#[utoipa::path(
    post,
    path = "/schedule/create",
    request_body = CreateScheduleRequest,
    responses(
        (status = 200, description = "Scheduled job created successfully", body = ScheduledJob),
        (status = 400, description = "Invalid schedule name, cron expression or workflow file", body = ErrorResponse),
        (status = 403, description = "The new schedule's runs would use a private model, and the \
                                      request carried neither the user-action proof nor a private \
                                      capability. Plain text; nothing was created"),
        (status = 409, description = "Job ID already exists", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn create_schedule(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateScheduleRequest>,
) -> Result<Json<ScheduledJob>, Response> {
    let scheduler = state.scheduler();

    // Issue #56: this made standing, unattended agent work for any holder of
    // the daemon secret. The job it makes names no chat, so its runs bind the
    // configured default model — and where that model is private, a run is a
    // new private-capability chat started with no person present, running a
    // workflow (and the extensions it names) of the caller's choosing. That is
    // the bind `POST /agent/start` refuses such a caller (SD-12), so this route
    // asks the same question of the same caller first. See
    // `session_reach::schedule_reach`.
    //
    // The job the gate is asked about is the job this handler creates, built
    // from the same request fields, so the answer cannot be about another one.
    let mut job = ScheduledJob {
        id: req.id,
        source: req.workflow_source,
        cron: req.cron,
        last_run: None,
        currently_running: false,
        paused: false,
        current_session_id: None,
        process_start_time: None,
        run_count: 0,
        max_runs: None,
        // `POST /schedule/create` schedules a workflow file, not a chat.
        creator_session_id: None,
        last_error: None,
        last_attempt: None,
        owns_source: None,
        armed_with_private_reach: None,
        accepted_public_model: None,
    };
    let admission =
        crate::routes::session_reach::schedule_reach(state.session_manager(), Some(&job), &headers)
            .await
            .map_err(IntoResponse::into_response)?;
    // What a run of this job is later held to: a caller admitted only to
    // public work does not get a private run by the model moving afterwards.
    job.armed_with_private_reach = admission.private_reach;

    // ⚠ The id names a FILE. `Path::join` throws its base away when the argument
    // is absolute and `..` resolves in the kernel, so an unvalidated `req.id`
    // was an arbitrary-file-write primitive on this route:
    // `{"id": "/tmp/pwned"}` wrote `/tmp/pwned.yaml`, and did so *before* the
    // cron was parsed and before the duplicate guard, so the file landed even
    // when this handler answered 400 or 409.
    //
    // Refused here as well as inside `add_scheduled_job` — the same function in
    // both places, so the two cannot drift — because a request this malformed
    // should not reach the scheduler at all.
    //
    // ⚠ The refusal carries the REASON. It used to answer a bare
    // `StatusCode::BAD_REQUEST` — a 400 with no body — and log the sentence
    // where only a developer would find it, so the client's JSON parse failed
    // and the dialog reported "Unexpected response format": a transport-shaped
    // error for a validation problem the user could have fixed in one keystroke.
    if let Err(error) = biorouter::scheduler::validate_schedule_id(&job.id) {
        tracing::warn!("Refusing schedule create with an invalid id: {error}");
        return Err(create_schedule_error(StatusCode::BAD_REQUEST, error).into_response());
    }
    tracing::info!(
        "Server: Calling scheduler.add_scheduled_job() for job '{}'",
        job.id
    );
    scheduler
        .add_scheduled_job(job.clone(), true)
        .await
        .map_err(|e| {
            tracing::error!("Error creating schedule: {e}");
            create_schedule_error(create_schedule_status(&e), e).into_response()
        })?;
    Ok(Json(job))
}

/// The status a failed create answers with.
///
/// Split out from the handler so the mapping can be asserted on its own — the
/// handler needs a live `AppState` and a real scheduler, which is exactly the
/// reason the old inline `match` had no test at all.
fn create_schedule_status(error: &biorouter::scheduler::SchedulerError) -> StatusCode {
    use biorouter::scheduler::SchedulerError;
    match error {
        SchedulerError::JobNotFound(_) => StatusCode::NOT_FOUND,
        SchedulerError::CronParseError(_) => StatusCode::BAD_REQUEST,
        SchedulerError::WorkflowLoadError(_) => StatusCode::BAD_REQUEST,
        SchedulerError::JobIdExists(_) => StatusCode::CONFLICT,
        // Reached only when a future caller skips the guard at the top of the
        // handler, and mapped anyway so such a caller still gets "you sent
        // something bad", not "the server broke".
        SchedulerError::InvalidJobId(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// A failed create, as the dialog will read it.
///
/// `ErrorResponse` is the shape the rest of `routes/` answers errors in
/// (`{"message": …}`, see `routes::errors`), so the client parses one body for
/// every route rather than one per handler. `SchedulerError`'s `Display` is
/// already written for a person — *"schedule id '…' may only contain letters,
/// digits, '-' and '_'"* — which is the whole sentence that used to be dropped.
fn create_schedule_error(
    status: StatusCode,
    error: biorouter::scheduler::SchedulerError,
) -> ErrorResponse {
    ErrorResponse {
        message: error.to_string(),
        status,
    }
}

#[utoipa::path(
    get,
    path = "/schedule/list",
    responses(
        (status = 200, description = "A list of scheduled jobs. Every schedule is listed, \
                                      including idle and paused ones — but `current_session_id` \
                                      and `creator_session_id` are omitted from any row naming a \
                                      chat this caller could not open, i.e. a private chat or one \
                                      that cannot be read, for a caller carrying neither the \
                                      user-action proof nor a private capability. For that \
                                      caller `accepted_public_model` is always omitted, and \
                                      `last_attempt`, `last_error` and `armed_with_private_reach` \
                                      are omitted when the schedule's work is private or \
                                      `last_attempt` names a chat it could not open. Fields are \
                                      redacted, ROWS are never dropped: a schedule is not a chat, \
                                      and an idle one names none", body = ListSchedulesResponse),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn list_schedules(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<ListSchedulesResponse>, StatusCode> {
    let scheduler = state.scheduler();

    tracing::info!("Server: Calling scheduler.list_scheduled_jobs()");
    let mut jobs = scheduler.list_scheduled_jobs().await;

    // Issue #56: every row named the chat that created the schedule and, for a
    // running one, the chat the run is in — to any holder of the daemon secret.
    //
    // ⚠ **REDACTION here, not the omission every other listing uses, and the
    // difference is the subject.** Elsewhere a row IS its chat's content, so the
    // row goes. A schedule is not a chat: it is a cron line and a workflow path
    // that merely *name* chats, and an idle or paused schedule names none at
    // all. Applying the sibling routes' "names no chat is unreadable" rule row
    // by row would therefore drop every non-running schedule for every caller
    // without a private capability — emptying the Schedules interface in order
    // to close an association. So every row stays and the two chat-naming
    // fields go, with the record of the last run where that run was private work.
    //
    // The two fields are asked about separately because they can name different
    // chats: a schedule created from a public chat can be running in a private
    // one, and the reverse.
    let caller = crate::routes::session_reach::http_caller(&headers).await;
    redact_unreachable_chats(&caller, state.session_manager(), &mut jobs).await;
    Ok(Json(ListSchedulesResponse { jobs }))
}

/// Blank the chat-naming fields of every row whose chat this caller could not
/// open, and the record of a last run that was private work. See
/// [`list_schedules`] for why this redacts rather than omits.
///
/// The record is `last_attempt` and `last_error`: the model and chat a run used,
/// and how it failed. A caller without private standing is not handed it when the
/// schedule's work is private, by `scheduler::schedule_work`, or when the record
/// itself names a chat that caller could not open, because work that is public
/// today may have been private when it ran.
///
/// Who last set the schedule going goes with that record. The decision to run it on a
/// public model is never handed to such a caller, because only private work has one.
///
/// Split out of the handler so the decision can be tested against real seeded
/// chats without going through the cron scheduler: `add_scheduled_job` registers
/// a task on the tokio-cron-scheduler, which is process-global while each
/// `#[tokio::test]` brings its own runtime, so seeding a schedule from one test
/// and listing it from another fails with `CantAdd` — measured. The route's own
/// wiring to this function is asserted by a body scan instead.
pub(crate) async fn redact_unreachable_chats(
    caller: &crate::routes::session_reach::HttpCaller,
    manager: &biorouter::session::session_manager::SessionManager,
    jobs: &mut [ScheduledJob],
) {
    // Work that names no chat is listed to exactly the callers with private
    // standing, so this asks for that standing and nothing about a chat.
    let private_standing = caller.lists_work(manager, None).await;
    for job in jobs.iter_mut() {
        if !private_standing {
            job.accepted_public_model = None;
        }
        // ⚠ Before the two ids below are blanked: `schedule_work` reads them both.
        if !private_standing
            && (job.last_attempt.is_some()
                || job.last_error.is_some()
                || job.armed_with_private_reach.is_some())
        {
            let runs: Vec<String> = job
                .last_attempt
                .iter()
                .flat_map(|run| [run.session_id.clone(), run.last_failed_session_id.clone()])
                .flatten()
                .collect();
            let mut shown = biorouter::scheduler::schedule_work(job, manager)
                .await
                .is_public();
            for run in runs {
                shown = shown && caller.lists_work(manager, Some(&run)).await;
            }
            if !shown {
                job.last_attempt = None;
                job.last_error = None;
                job.armed_with_private_reach = None;
            }
        }
        // Asked separately because the two can name DIFFERENT chats: a schedule
        // created from a public chat can be running in a private one, and the
        // reverse.
        if let Some(chat) = job.current_session_id.clone() {
            if !caller.lists_work(manager, Some(&chat)).await {
                job.current_session_id = None;
            }
        }
        if let Some(chat) = job.creator_session_id.clone() {
            if !caller.lists_work(manager, Some(&chat)).await {
                job.creator_session_id = None;
            }
        }
    }
}

#[utoipa::path(
    delete,
    path = "/schedule/delete/{id}",
    params(
        ("id" = String, Path, description = "ID of the schedule to delete")
    ),
    responses(
        (status = 204, description = "Scheduled job deleted successfully"),
        (status = 403, description = "The schedule's work is private — its runs use a private \
                                      model, or it was created from or is running in a chat this \
                                      caller could not open — or there is no such schedule, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Plain text, the same for each of these; \
                                      nothing was removed"),
        (status = 404, description = "Scheduled job not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn delete_schedule(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Response> {
    let scheduler = state.scheduler();
    // Issue #56: removing a schedule removes its work, and stopping private
    // work is never easier than reaching it — the rule `POST
    // /schedule/{id}/kill` already applies to the run itself. Resolved, then
    // gated, before anything is removed.
    let job = named_schedule(&state, &id).await;
    crate::routes::session_reach::schedule_reach(state.session_manager(), job.as_ref(), &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    // ⚠ `true` asks for the workflow file; it no longer grants it. This route
    // never reads the job, so it cannot tell the private copy the scheduler made
    // for itself from a pointer at the user's own workflow — and while the flag
    // WAS the permission, deleting a schedule added from a workflow row deleted
    // that workflow. `scheduler::scheduler_owns_source` now has the last word.
    scheduler
        .remove_scheduled_job(&id, true)
        .await
        .map_err(|e| {
            tracing::error!("Error deleting schedule '{id}': {e}");
            match e {
                biorouter::scheduler::SchedulerError::JobNotFound(_) => {
                    StatusCode::NOT_FOUND.into_response()
                }
                _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        })?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/schedule/{id}/run_now",
    params(
        ("id" = String, Path, description = "ID of the schedule to run")
    ),
    responses(
        (status = 200, description = "Scheduled job triggered successfully, returns new session ID", body = RunNowResponse),
        (status = 403, description = "The schedule's work is private — its runs use a private \
                                      model, or it was created from or is running in a chat this \
                                      caller could not open — or there is no such schedule, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Plain text, the same for each of these; \
                                      nothing was run"),
        (status = 404, description = "Scheduled job not found"),
        (status = 500, description = "Internal server error when trying to run the job")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn run_now_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<RunNowResponse>, (StatusCode, String)> {
    let scheduler = state.scheduler();

    // Issue #56: this started a run for any holder of the daemon secret — a new
    // chat, bound with no person present to the creating chat's model or the
    // configured default, answering with that chat's id. Measured on `main`
    // (1038a113) against a daemon configured with a private model: HTTP 200 and
    // `{"session_id":…}` naming a private chat that `GET /sessions/{id}`
    // refused the same caller. The job is resolved once, gated, and the same
    // resolved job is what the display name below is read from.
    let job = named_schedule(&state, &id).await;
    let admission = crate::routes::session_reach::schedule_reach(
        state.session_manager(),
        job.as_ref(),
        &headers,
    )
    .await
    .map_err(|refusal| (refusal.status, refusal.message.to_string()))?;

    let (workflow_display_name, workflow_version_opt) = if let Some(job) = job {
        let workflow_display_name = std::path::Path::new(&job.source)
            .file_name()
            .and_then(|name| name.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| id.clone());

        let workflow_version_opt =
            tokio::fs::read_to_string(&job.source)
                .await
                .ok()
                .and_then(|content: String| {
                    biorouter::workflow::template_workflow::parse_workflow_content(
                        &content,
                        Some(
                            std::path::Path::new(&job.source)
                                .parent()
                                .unwrap_or_else(|| std::path::Path::new(""))
                                .to_string_lossy()
                                .to_string(),
                        ),
                    )
                    .ok()
                    .map(|(r, _)| r.version)
                });

        (workflow_display_name, workflow_version_opt)
    } else {
        (id.clone(), None)
    };

    let workflow_version_tag = workflow_version_opt.as_deref().unwrap_or("");
    tracing::info!(
        counter.biorouter.workflow_runs = 1,
        workflow_name = %workflow_display_name,
        workflow_version = %workflow_version_tag,
        session_type = "schedule",
        interface = "server",
        "Workflow execution started"
    );

    tracing::info!("Server: Calling scheduler.run_now() for job '{}'", id);

    // `_armed`: THIS run is held to this caller's standing. Admitted to public
    // work, it is refused if the model moves to a private one before it binds.
    match scheduler.run_now_armed(&id, admission.private_reach).await {
        Ok(session_id) => Ok(Json(RunNowResponse { session_id })),
        Err(e) => match classify_run_now_error(&id, &e) {
            // The sentinel `ScheduleDetailView.tsx` branches on.
            RunNowOutcome::Cancelled => {
                tracing::info!("Run now of schedule '{id}' was stopped");
                Ok(Json(RunNowResponse {
                    session_id: "CANCELLED".to_string(),
                }))
            }
            // The answer carries the run's own error. The log does not.
            RunNowOutcome::Failed(status, message) => {
                tracing::error!(
                    "Run now of schedule '{id}' failed: {}",
                    e.run_failure_for_log()
                );
                Err((status, message))
            }
        },
    }
}

/// What a failed `scheduler.run_now` means to the client.
#[derive(Debug, PartialEq, Eq)]
enum RunNowOutcome {
    /// Not a failure at all: the user stopped the run.
    Cancelled,
    Failed(StatusCode, String),
}

/// Classify a failed `run_now` into the status and the **message** the caller
/// sees.
///
/// The message half is the fix. This handler used to answer every non-404 with a
/// bare `StatusCode`, so the response had no body and the client had nothing but
/// the number — which throws away the two errors here that were written to be
/// read by a person: the privacy barrier's refusal, which says exactly what the
/// user must change ("this chat is private and the model it is bound to is
/// public; switch it to a private model"), and the scheduler's own failure text,
/// the same string the schedules view shows as `last_error`. Both arrived at the
/// run-now toast as an anonymous 500.
///
/// ⚠ A refusal's **status** stays 500 rather than becoming a 403, and that is a
/// deliberate limit rather than an oversight: `#[utoipa::path]` above declares
/// 200/404/500, `ui/desktop/openapi.json` is generated from it, and CI fails on
/// drift between the two (`scripts/check-openapi-schema.sh`). A new status would
/// need that spec and the generated TypeScript client regenerated alongside.
/// Adding a *body* needs neither, because utoipa reads the attribute and not the
/// handler's return type.
fn classify_run_now_error(id: &str, error: &biorouter::scheduler::SchedulerError) -> RunNowOutcome {
    use biorouter::scheduler::SchedulerError;
    match error {
        SchedulerError::JobNotFound(_) => RunNowOutcome::Failed(
            StatusCode::NOT_FOUND,
            format!("Schedule '{id}' was not found."),
        ),
        // A stopped run is not a failed one. Issue #148B: until the scheduler
        // learned to tell cancellation from success this branch was unreachable
        // — nothing produced the marker, because a killed run reported `Ok` and
        // advanced the schedule's `last_run` cursor. The literal that used to be
        // typed here now comes from the scheduler that emits it, so a reword
        // cannot silently strand this arm again.
        SchedulerError::AnyhowError(err) if err.to_string().contains(RUN_CANCELLED_MARKER) => {
            RunNowOutcome::Cancelled
        }
        other => RunNowOutcome::Failed(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
    }
}

#[utoipa::path(
    get,
    path = "/schedule/{id}/sessions",
    params(
        ("id" = String, Path, description = "ID of the schedule"),
        SessionsQuery // This will automatically pick up 'limit' as a query parameter
    ),
    responses(
        (status = 200, description = "A list of session display info, holding only the runs this \
                                      caller could open: a private run is omitted for a caller \
                                      with neither the user-action proof nor a private capability, \
                                      as it is from `GET /sessions`", body = Vec<SessionDisplayInfo>),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn sessions_handler(
    State(state): State<Arc<AppState>>,
    Path(schedule_id_param): Path<String>, // Renamed to avoid confusion with session_id
    Query(query_params): Query<SessionsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<SessionDisplayInfo>>, StatusCode> {
    let scheduler = state.scheduler();
    // Issue #56, QA 2026-09-10 M1: a schedule's runs, by name and working
    // directory — the rows `GET /sessions` lists, through another door. Filtered
    // by the same rule, and BEFORE the limit, so a page of private runs does not
    // leave a caller with an empty page and the impression there were none.
    let caller = crate::routes::session_reach::http_caller(&headers).await;

    let excluded = caller
        .excluded_crew_sessions()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    match scheduler.sessions(&schedule_id_param, usize::MAX).await {
        Ok(session_tuples) => {
            let mut display_infos = Vec::new();
            for (session_name, session) in session_tuples
                .into_iter()
                .filter(|(_, session)| {
                    caller.lists_session(session.privacy_tier) && !excluded.contains(&session.id)
                })
                .take(query_params.limit)
            {
                display_infos.push(SessionDisplayInfo {
                    id: session_name.clone(),
                    name: session.name,
                    created_at: session.created_at.to_rfc3339(),
                    working_dir: session.working_dir.to_string_lossy().into_owned(),
                    schedule_id: session.schedule_id,
                    message_count: session.message_count,
                    total_tokens: session.total_tokens,
                    input_tokens: session.input_tokens,
                    output_tokens: session.output_tokens,
                    accumulated_total_tokens: session.accumulated_total_tokens,
                    accumulated_input_tokens: session.accumulated_input_tokens,
                    accumulated_output_tokens: session.accumulated_output_tokens,
                });
            }
            Ok(Json(display_infos))
        }
        Err(e) => {
            tracing::error!("Error fetching sessions for schedule '{schedule_id_param}': {e}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[utoipa::path(
    post,
    path = "/schedule/{id}/pause",
    params(
        ("id" = String, Path, description = "ID of the schedule to pause")
    ),
    responses(
        (status = 204, description = "Scheduled job paused successfully"),
        (status = 403, description = "The schedule's work is private — its runs use a private \
                                      model, or it was created from or is running in a chat this \
                                      caller could not open — or there is no such schedule, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Plain text, the same for each of these; \
                                      nothing was paused"),
        (status = 404, description = "Scheduled job not found"),
        (status = 400, description = "Cannot pause a currently running job"),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn pause_schedule(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Response> {
    let scheduler = state.scheduler();
    // Issue #56: pausing is stopping a schedule's future work. Gated before the
    // scheduler is asked, whose "cannot pause a running schedule" would
    // otherwise answer ahead of the refusal.
    let job = named_schedule(&state, &id).await;
    crate::routes::session_reach::schedule_reach(state.session_manager(), job.as_ref(), &headers)
        .await
        .map_err(IntoResponse::into_response)?;

    scheduler.pause_schedule(&id).await.map_err(|e| {
        tracing::error!("Error pausing schedule '{id}': {e}");
        match e {
            biorouter::scheduler::SchedulerError::JobNotFound(_) => StatusCode::NOT_FOUND,
            biorouter::scheduler::SchedulerError::AnyhowError(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
        .into_response()
    })?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/schedule/{id}/unpause",
    params(
        ("id" = String, Path, description = "ID of the schedule to unpause")
    ),
    responses(
        (status = 204, description = "Scheduled job unpaused successfully"),
        (status = 403, description = "The schedule's work is private — its runs use a private \
                                      model, or it was created from or is running in a chat this \
                                      caller could not open — or there is no such schedule, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Plain text, the same for each of these; \
                                      nothing was resumed"),
        (status = 404, description = "Scheduled job not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn unpause_schedule(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Response> {
    let scheduler = state.scheduler();
    // Issue #56: resuming re-arms unattended runs on the schedule's model —
    // `run_now` on a timer — so it asks what `run_now` asks.
    let job = named_schedule(&state, &id).await;
    let admission = crate::routes::session_reach::schedule_reach(
        state.session_manager(),
        job.as_ref(),
        &headers,
    )
    .await
    .map_err(IntoResponse::into_response)?;

    // Recorded with the resume: its runs are held to this caller's standing.
    scheduler
        .unpause_schedule_armed(&id, admission.private_reach)
        .await
        .map_err(|e| {
            tracing::error!("Error unpausing schedule '{id}': {e}");
            match e {
                biorouter::scheduler::SchedulerError::JobNotFound(_) => StatusCode::NOT_FOUND,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            }
            .into_response()
        })?;
    accept_public_model(admission.by_the_person, scheduler.as_ref(), &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Issue #56: a person who saves a schedule again, or resumes it, after a run was
/// refused because its private work would have used a public model
/// (`scheduler::SCHEDULED_RUN_PRIVATE_WORK`) has decided that it may.
/// `Scheduler::accept_public_model` says when the press is that decision. Records
/// nothing for any other caller, or when the last run was not refused.
async fn accept_public_model(
    by_the_person: bool,
    scheduler: &dyn biorouter::scheduler_trait::SchedulerTrait,
    id: &str,
) -> Result<(), Response> {
    if !by_the_person {
        return Ok(());
    }
    scheduler.accept_public_model(id).await.map_err(|e| {
        tracing::error!("Could not record the decision on schedule '{id}': {e}");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })
}

#[utoipa::path(
    put,
    path = "/schedule/{id}",
    params(
        ("id" = String, Path, description = "ID of the schedule to update")
    ),
    request_body = UpdateScheduleRequest,
    responses(
        (status = 200, description = "Scheduled job updated successfully. The job as `GET \
                                      /schedule/list` shows it to this caller: \
                                      `current_session_id` and `creator_session_id` are omitted \
                                      when they name a chat the caller could not open, and \
                                      `last_attempt`, `last_error`, `armed_with_private_reach` \
                                      and `accepted_public_model` when that listing omits them", body = ScheduledJob),
        (status = 403, description = "The schedule's work is private — its runs use a private \
                                      model, or it was created from or is running in a chat this \
                                      caller could not open — or there is no such schedule, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Plain text, the same for each of these; \
                                      nothing was changed"),
        (status = 404, description = "Scheduled job not found"),
        (status = 400, description = "Cannot update a currently running job or invalid request"),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
async fn update_schedule(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateScheduleRequest>,
) -> Result<Json<ScheduledJob>, Response> {
    let scheduler = state.scheduler();
    // Issue #56: re-timing a schedule changes when its work runs, and this
    // route answered with the WHOLE job. Measured on `main` (1038a113): `PUT
    // /schedule/{id}` with the job's own cron — a change of nothing — handed a
    // secret-only caller `creator_session_id` naming a private chat, the one
    // field `GET /schedule/list` beside it redacts for that caller. Gated first,
    // and the answer is redacted exactly as the listing is.
    let job = named_schedule(&state, &id).await;
    let admission = crate::routes::session_reach::schedule_reach(
        state.session_manager(),
        job.as_ref(),
        &headers,
    )
    .await
    .map_err(IntoResponse::into_response)?;

    // Recorded with the new time, even an unchanged one: its runs are held to
    // this caller's standing.
    scheduler
        .update_schedule_armed(&id, req.cron, admission.private_reach)
        .await
        .map_err(|e| {
            tracing::error!("Error updating schedule '{id}': {e}");
            match e {
                biorouter::scheduler::SchedulerError::JobNotFound(_) => StatusCode::NOT_FOUND,
                biorouter::scheduler::SchedulerError::AnyhowError(_) => StatusCode::BAD_REQUEST,
                biorouter::scheduler::SchedulerError::CronParseError(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            }
            .into_response()
        })?;
    accept_public_model(admission.by_the_person, scheduler.as_ref(), &id).await?;

    let Some(updated_job) = named_schedule(&state, &id).await else {
        return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };
    // The same redaction as the listing, through the same function: the gate
    // above admitted this caller to the schedule's WORK, and a run can start in
    // a chat between that decision and this answer.
    let caller = crate::routes::session_reach::http_caller(&headers).await;
    let mut answer = [updated_job];
    redact_unreachable_chats(&caller, state.session_manager(), &mut answer).await;
    let [updated_job] = answer;

    Ok(Json(updated_job))
}

#[utoipa::path(
    post,
    path = "/schedule/{id}/kill",
    params(
        ("id" = String, Path, description = "ID of the schedule whose run should be stopped")
    ),
    responses(
        (status = 200, description = "Running job killed successfully"),
        (status = 403, description = "The run belongs to a chat this caller could not open — a \
                                      private chat, or one that cannot be read — and the request \
                                      carried neither the user-action proof nor a private \
                                      capability. Plain text, byte-for-byte what `GET \
                                      /sessions/{session_id}` answers, and the same for a \
                                      schedule that is not running and one that does not exist, \
                                      so a refusal says nothing about the run. Nothing was \
                                      stopped"),
        (status = 404, description = "No such schedule"),
        (status = 400, description = "Nothing was stopped: the schedule is not running, its run \
                                      had already finished, or it has started a DIFFERENT run \
                                      since this request was authorized — the last of which is \
                                      refused rather than applied to a run the caller was not \
                                      admitted to. The message says which"),
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
pub async fn kill_running_job(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<KillJobResponse>, Response> {
    let scheduler = state.scheduler();

    // Issue #56: this stopped ANY chat's scheduled run for any holder of the
    // daemon secret. `POST /active_work/{id}/cancel` gates the very same kill,
    // reached by the very same schedule id, so leaving this open did not merely
    // leave a residual — it made that gate bypassable by a one-word change of
    // URL, which reads as protection while being none.
    //
    // Resolve the run to the chat it is in and ask the chat READ's own gate
    // BEFORE anything is stopped, exactly as the cancel route does: the same
    // status and the same bytes, and the same answer for a schedule that is not
    // running and for one that does not exist, so a refusal says nothing about
    // which it was.
    let owner = scheduler
        .get_running_job_info(&id)
        .await
        .ok()
        .flatten()
        .map(|(session_id, _)| session_id);
    crate::routes::session_reach::work_reach(state.session_manager(), owner.as_deref(), &headers)
        .await
        .map_err(IntoResponse::into_response)?;

    // ⚠ The success message below is only true because `kill_running_job` now
    // FAILS when there was nothing to cancel. It used to return `Ok(())` whenever
    // the cancel-token registry held no token for the schedule, so this route
    // reported "Successfully killed running job" for a Stop that stopped
    // nothing — the #148 cancel complaint.
    // The session-CHECKED kill: `owner` is the run this request was authorized
    // against, and the scheduler holds its `jobs` lock across the check and the
    // cancel, so a run that changed between the gate above and here is refused
    // rather than stopped. See `Scheduler::kill_running_job_in_session`.
    scheduler
        .kill_running_job_in_session(&id, owner.as_deref())
        .await
        .map_err(|e| {
            tracing::error!("Error killing running job '{id}': {e}");
            classify_kill_error(&e).into_response()
        })?;

    Ok(Json(KillJobResponse {
        message: format!("Successfully killed running job '{}'", id),
    }))
}

/// Turn a refused Stop into the status and the **message** the caller sees.
///
/// The message half matters more here than anywhere else on this route file.
/// `Scheduler::kill_running_job` now fails when there was no run to cancel —
/// before that it returned `Ok(())` and this route answered "Successfully killed
/// running job" for a Stop that stopped nothing, which is the #148 cancel
/// complaint. A bare `StatusCode` would replace that lie with a silent 400,
/// which is barely better: the whole content of the answer is the sentence
/// *"it is marked running but the run has already finished, or it was started by
/// another Biorouter process"*, and the user needs to read it.
fn classify_kill_error(error: &biorouter::scheduler::SchedulerError) -> (StatusCode, String) {
    use biorouter::scheduler::SchedulerError;
    let status = match error {
        SchedulerError::JobNotFound(_) => StatusCode::NOT_FOUND,
        SchedulerError::AnyhowError(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

#[utoipa::path(
    get,
    path = "/schedule/{id}/inspect",
    params(
        ("id" = String, Path, description = "ID of the schedule to inspect")
    ),
    responses(
        (status = 200, description = "Running job information", body = InspectJobResponse),
        (status = 403, description = "The run belongs to a chat this caller could not open, and \
                                      the request carried neither the user-action proof nor a \
                                      private capability. Identical to the answer for a schedule \
                                      that is not running and for one that does not exist, so a \
                                      refusal says nothing about the run"),
        (status = 404, description = "Scheduled job not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "schedule"
)]
#[axum::debug_handler]
pub async fn inspect_running_job(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<InspectJobResponse>, Response> {
    let scheduler = state.scheduler();

    // Issue #56: this named the chat a schedule is running in, plus when the
    // run started, to any holder of the daemon secret — precisely the
    // association `GET /active_work` omits and `GET /schedule/list` now
    // redacts. Resolved once, gated on that chat, and the resolved value is
    // what the answer is built from: asking the scheduler a second time after
    // the gate would be a second read of a fact that can change.
    let info = scheduler.get_running_job_info(&id).await;
    let owner = info
        .as_ref()
        .ok()
        .and_then(|i| i.as_ref())
        .map(|(session_id, _)| session_id.clone());
    crate::routes::session_reach::work_reach(state.session_manager(), owner.as_deref(), &headers)
        .await
        .map_err(IntoResponse::into_response)?;

    match info {
        Ok(info) => {
            if let Some((session_id, start_time)) = info {
                let duration = chrono::Utc::now().signed_duration_since(start_time);
                Ok(Json(InspectJobResponse {
                    session_id: Some(session_id),
                    process_start_time: Some(start_time.to_rfc3339()),
                    running_duration_seconds: Some(duration.num_seconds()),
                }))
            } else {
                Ok(Json(InspectJobResponse {
                    session_id: None,
                    process_start_time: None,
                    running_duration_seconds: None,
                }))
            }
        }
        Err(e) => {
            tracing::error!("Error inspecting running job '{id}': {e}");
            match e {
                biorouter::scheduler::SchedulerError::JobNotFound(_) => {
                    Err(StatusCode::NOT_FOUND.into_response())
                }
                _ => Err(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
            }
        }
    }
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/schedule/create", post(create_schedule))
        .route("/schedule/list", get(list_schedules))
        .route("/schedule/delete/{id}", delete(delete_schedule)) // Corrected
        .route("/schedule/{id}", put(update_schedule))
        .route("/schedule/{id}/run_now", post(run_now_handler)) // Corrected
        .route("/schedule/{id}/pause", post(pause_schedule))
        .route("/schedule/{id}/unpause", post(unpause_schedule))
        .route("/schedule/{id}/kill", post(kill_running_job))
        .route("/schedule/{id}/inspect", get(inspect_running_job))
        .route("/schedule/{id}/sessions", get(sessions_handler)) // Corrected
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use biorouter::scheduler::SchedulerError;

    /// Issue #148B, the terminal half of it. A run the user stopped is not a
    /// failure: `ScheduleDetailView.tsx` branches on the `CANCELLED` session id,
    /// and it only ever sees it because this classification exists.
    ///
    /// Fails an implementation that treats every `AnyhowError` as a 500.
    #[test]
    fn a_stopped_run_is_reported_as_cancelled_not_as_a_failure() {
        let stopped = SchedulerError::AnyhowError(anyhow!(
            "the run was stopped, so it {RUN_CANCELLED_MARKER} rather than finishing; \
             the schedule's last-run cursor was not advanced"
        ));
        assert_eq!(
            classify_run_now_error("nightly", &stopped),
            RunNowOutcome::Cancelled
        );
    }

    /// The privacy barrier's refusal is written to be read by the person at the
    /// keyboard — it names what they have to change. It used to reach the
    /// run-now toast as an anonymous 500 with an empty body, so none of that
    /// sentence survived the route.
    ///
    /// Fails the `Err(StatusCode::INTERNAL_SERVER_ERROR)` implementation this
    /// replaced: there is no body for the assertion to look at.
    #[test]
    fn a_privacy_refusal_reaches_the_client_as_words_not_only_a_number() {
        let refused = SchedulerError::AnyhowError(anyhow!(
            "the privacy barrier refused this run's turn, so no work was done and the \
             schedule's last-run cursor was not advanced. This chat is private and the \
             model it is bound to is public; switch it to a private model."
        ));
        let RunNowOutcome::Failed(status, message) = classify_run_now_error("nightly", &refused)
        else {
            panic!("a refusal is a failure, not a cancellation");
        };
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            message.contains("switch it to a private model"),
            "the repair instruction must survive the route: {message}"
        );
        assert!(
            message.contains("privacy barrier refused"),
            "and so must the reason: {message}"
        );
    }

    /// A missing schedule is still a 404, and now says which one.
    #[test]
    fn a_missing_schedule_is_a_404_that_names_it() {
        let missing = SchedulerError::JobNotFound("nightly".to_string());
        let RunNowOutcome::Failed(status, message) = classify_run_now_error("nightly", &missing)
        else {
            panic!("a missing schedule is a failure");
        };
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(message.contains("nightly"), "{message}");
    }

    /// Every other scheduler failure keeps its own sentence too — this is the
    /// string the schedules view shows as `last_error`, and the run-now toast
    /// should not be the one surface that reduces it to "500".
    #[test]
    fn an_ordinary_failure_keeps_its_message() {
        let broken = SchedulerError::CronParseError("expected 5 or 6 fields, got 2".to_string());
        let RunNowOutcome::Failed(status, message) = classify_run_now_error("nightly", &broken)
        else {
            panic!("a broken cron is a failure");
        };
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(message.contains("expected 5 or 6 fields"), "{message}");
    }

    /// A refused Stop has to arrive as words. `Scheduler::kill_running_job` now
    /// fails when there was no run to cancel — it used to return `Ok(())`, and
    /// this route answered "Successfully killed running job" for a Stop that
    /// stopped nothing (#148). Replacing that lie with a bare 400 is barely
    /// better; the sentence is the answer.
    ///
    /// Fails the `Err(StatusCode::BAD_REQUEST)` implementation this replaced:
    /// there is no body for the assertion to look at.
    ///
    /// ⚠ This deliberately does NOT reach across into `biorouter`'s source with
    /// `include_str!`. An earlier version of this test did, and it was measured
    /// useless: mutating `scheduler.rs` recompiled `biorouter` but cargo reused
    /// the already-built `biorouter_server` test binary, so the pin read the
    /// *old* text and passed. A cross-crate source pin is a test that can go
    /// stale without anything saying so.
    #[test]
    fn a_refused_stop_reaches_the_client_as_words_not_only_a_number() {
        let nothing_to_cancel = SchedulerError::AnyhowError(anyhow!(
            "Schedule 'nightly' has no run this process can stop: it is marked running but the \
             run has already finished, or it was started by another Biorouter process. Nothing \
             was cancelled."
        ));
        let (status, message) = classify_kill_error(&nothing_to_cancel);
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            message.contains("Nothing was cancelled"),
            "the user must be able to tell a Stop that stopped nothing from one that worked: \
             {message}"
        );

        let missing = SchedulerError::JobNotFound("nightly".to_string());
        let (status, message) = classify_kill_error(&missing);
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(message.contains("nightly"), "{message}");
    }

    /// The reported defect: **New schedule** with the name
    /// `<img src=x onerror=alert(1)>` answered *"Failed to create schedule:
    /// Unexpected response format"* — a transport-shaped report for a
    /// validation problem the user could fix in one keystroke.
    ///
    /// The cause was a bare `StatusCode::BAD_REQUEST`: axum sends that with **no
    /// body**, so the client's JSON parse was the thing that actually failed and
    /// the real reason only ever reached a `tracing::warn!`.
    ///
    /// Asserted through `IntoResponse`, because the shape of the body is the
    /// finding — a test that only read `ErrorResponse.message` would pass on an
    /// implementation that never serialises it.
    #[tokio::test]
    async fn an_invalid_schedule_name_is_refused_with_the_reason_in_the_body() {
        use axum::body::to_bytes;
        use axum::response::IntoResponse;

        let hostile = "<img src=x onerror=alert(1)>";
        let error = biorouter::scheduler::validate_schedule_id(hostile)
            .expect_err("a name that names a file must still be refused");
        let response = create_schedule_error(create_schedule_status(&error), error).into_response();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&body)
            .expect("the client parses this as JSON; an empty body is the bug");
        let message = parsed["message"].as_str().expect("no message field");
        assert!(
            message.contains("may only contain letters, digits"),
            "the refusal must state the rule: {message}"
        );
        assert!(
            message.contains(hostile),
            "and name the value it refused: {message}"
        );
    }

    /// The id validation is a security boundary — it closes an arbitrary-file
    /// write — so reporting it better must not move it. The refusal still
    /// happens in the handler, *before* anything is handed to the scheduler.
    ///
    /// Structural, because the regression is a deletion: rewriting the error
    /// arm is exactly the edit that would drop the guard, and the route would
    /// then still answer a readable 400 from inside `add_scheduled_job` — after
    /// the request had already reached it.
    #[test]
    fn the_name_is_still_refused_in_the_handler_before_the_scheduler_sees_it() {
        let src = include_str!("schedule.rs");
        let (_, after) = src
            .split_once("async fn create_schedule(")
            .expect("create_schedule is gone");
        let (body, _) = after
            .split_once("\n/// The status a failed create")
            .expect("could not find the end of create_schedule");
        let guard = body
            .find("validate_schedule_id(&job.id)")
            .expect("the handler no longer refuses an invalid name itself");
        let handoff = body
            .find(".add_scheduled_job(")
            .expect("the handler no longer schedules anything");
        assert!(
            guard < handoff,
            "the name must be refused before the scheduler is handed the request"
        );

        // And the rule itself is unchanged: what was refused is still refused.
        for name in [
            "<img src=x onerror=alert(1)>",
            "{{ 7*7 }}",
            "/tmp/pwned",
            "",
        ] {
            assert!(
                biorouter::scheduler::validate_schedule_id(name).is_err(),
                "{name:?} must still be refused"
            );
        }
        assert!(biorouter::scheduler::validate_schedule_id("daily-summary_job").is_ok());
    }

    /// Issue #56. The record of a run names the model and chat it used and says
    /// how it failed. A caller without private standing keeps every ROW, as
    /// before, and is not handed the record of a run that was private work: the
    /// schedule's work is private, by `scheduler::schedule_work`, or the record
    /// names a chat this caller could not open.
    ///
    /// The rows are built by hand and the chats are real, for the reason
    /// [`redact_unreachable_chats`] gives.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_listing_keeps_every_row_and_clears_the_record_of_a_private_run() {
        use biorouter::privacy::SessionClassification;
        use biorouter::scheduler::ScheduledRunDiagnostics;
        use biorouter::session::session_manager::{SessionManager, SessionType};

        async fn chat(manager: &SessionManager, provider: &str, private: bool) -> String {
            let session = manager
                .create_session(
                    std::path::PathBuf::from("/tmp/schedule_listing"),
                    "schedule listing fixture".to_string(),
                    SessionType::User,
                )
                .await
                .unwrap();
            let mut update = manager.update(&session.id).provider_name(provider);
            if private {
                update = update.raise_privacy(SessionClassification::Private, "turn:versa_azure");
            }
            update.apply().await.unwrap();
            session.id
        }

        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let public = chat(&manager, "br-public-probe", false).await;
        let private = chat(&manager, "br-public-probe", true).await;
        let private_model = chat(&manager, "versa_azure", false).await;

        let row =
            |id: &str, creator: &str, run: Option<&str>, last_failed: Option<&str>| ScheduledJob {
                id: id.to_string(),
                source: format!("/tmp/{id}.yaml"),
                cron: "0 0 0 1 1 *".to_string(),
                last_run: None,
                currently_running: false,
                paused: false,
                current_session_id: None,
                process_start_time: None,
                run_count: 0,
                max_runs: None,
                creator_session_id: Some(creator.to_string()),
                last_error: Some(format!("the run error of {id}")),
                last_attempt: Some(ScheduledRunDiagnostics {
                    attempted_at: chrono::Utc::now(),
                    provider: Some("br-public-probe".to_string()),
                    model: Some("m".to_string()),
                    session_id: run.map(str::to_owned),
                    last_failed_session_id: last_failed.map(str::to_owned),
                    phase: "turn".to_string(),
                    failure_kind: Some("unknown".to_string()),
                }),
                owns_source: None,
                armed_with_private_reach: Some(true),
                accepted_public_model: Some(true),
            };
        let (public_run, private_run) = (Some(public.as_str()), Some(private.as_str()));
        let mut running = row("runs-in-a-private-chat", &public, public_run, None);
        running.currently_running = true;
        running.current_session_id = Some(private.clone());
        let rows = [
            // (the row, may a caller without private standing read its record?)
            (row("made-from-private", &private, public_run, None), false),
            (row("private-model", &private_model, None, None), false),
            (row("chat-is-gone", "no-such-chat", None, None), false),
            (running, false),
            (row("run-was-private", &public, private_run, None), false),
            (
                row("earlier-run-was-private", &public, public_run, private_run),
                false,
            ),
            (row("public-work", &public, public_run, public_run), true),
            (row("public-work-with-no-run", &public, None, None), true),
        ];
        let given: Vec<ScheduledJob> = rows.iter().map(|(job, _)| job.clone()).collect();
        let shown = |jobs: &[ScheduledJob]| serde_json::to_value(jobs).unwrap();

        // A caller that states a private model is answered as before.
        let mut stated = HeaderMap::new();
        stated.insert("x-caller-provider", "versa_azure".parse().unwrap());
        let caller = crate::routes::session_reach::http_caller(&stated).await;
        let mut jobs = given.clone();
        redact_unreachable_chats(&caller, &manager, &mut jobs).await;
        assert_eq!(shown(&jobs), shown(&given));

        // A caller that proves nothing keeps the rows and loses the private records.
        let caller = crate::routes::session_reach::http_caller(&HeaderMap::new()).await;
        let mut jobs = given.clone();
        redact_unreachable_chats(&caller, &manager, &mut jobs).await;
        assert_eq!(jobs.len(), rows.len(), "a row was dropped; rows never are");
        for (answered, (asked, may_read_the_record)) in jobs.iter().zip(&rows) {
            let mut expected = asked.clone();
            if !may_read_the_record {
                expected.last_attempt = None;
                expected.last_error = None;
                expected.armed_with_private_reach = None;
            }
            // Only private work has this decision to record.
            expected.accepted_public_model = None;
            // The two chat ids are blanked as before.
            expected.current_session_id = None;
            expected
                .creator_session_id
                .take_if(|creator| *creator != public && *creator != private_model);
            assert_eq!(
                shown(std::slice::from_ref(answered)),
                shown(std::slice::from_ref(&expected)),
                "`{}`",
                asked.id
            );
        }
    }

    /// These routes say what went wrong through `tracing`. A line printed past it has no level, and
    /// the desktop app keeps the daemon's error output in a log of its own. What the run now line
    /// may say is held by `tests/daemon_keeps_chat_text_out_of_logs.rs`.
    #[test]
    fn no_route_prints_past_the_log() {
        let (routes, _) = include_str!("schedule.rs")
            .split_once("#[cfg(test)]\nmod tests {")
            .expect("could not find the end of the routes");
        for print in ["println!(", "print!(", "dbg!("] {
            assert!(!routes.contains(print), "a route uses {print}");
        }
    }

    /// The person's decision about a public model can fail to be stored when the stored list does not
    /// parse. The log says where the list is wrong, without what stands there.
    #[test]
    fn a_decision_that_was_not_stored_keeps_the_stored_list_out_of_the_log() {
        use biorouter::scheduler::{Scheduler, SCHEDULED_RUN_PRIVATE_WORK};
        use biorouter::session::SessionManager;

        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("schedule.json");
        let pressed = async {
            let sessions = Arc::new(SessionManager::new(dir.path().to_path_buf()));
            let scheduler = Scheduler::new(list.clone(), sessions).await.unwrap();
            let job = serde_json::json!({
                "id": "nightly",
                "source": dir.path().join("nightly.yaml"),
                "cron": "0 0 0 1 1 *",
                "last_run": null,
                "last_error": SCHEDULED_RUN_PRIVATE_WORK,
            });
            let job = serde_json::from_value(job).unwrap();
            scheduler.add_scheduled_job(job, false).await.unwrap();
            std::fs::write(&list, r#"["zebraword"]"#).unwrap();
            accept_public_model(true, scheduler.as_ref(), "nightly").await
        };
        let line = format!(
            "Could not record the decision on schedule 'nightly': Storage error: {} is not a valid \
             schedule list (a value of the wrong kind at line 1 column 12)",
            list.display()
        );
        let answer = biorouter_mcp::test_tracing::unmarked_after(&[line.as_str()], pressed);
        assert_eq!(
            answer.unwrap_err().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    /// A create that fails for a reason other than the name keeps its own
    /// status, and now carries its own sentence rather than an anonymous number.
    #[test]
    fn each_create_failure_keeps_its_status_and_gains_its_words() {
        for (error, expected) in [
            (
                SchedulerError::JobIdExists("nightly".to_string()),
                StatusCode::CONFLICT,
            ),
            (
                SchedulerError::CronParseError("not a cron".to_string()),
                StatusCode::BAD_REQUEST,
            ),
            (
                SchedulerError::WorkflowLoadError("no such file".to_string()),
                StatusCode::BAD_REQUEST,
            ),
            (
                SchedulerError::InvalidJobId("not a slug".to_string()),
                StatusCode::BAD_REQUEST,
            ),
            (
                SchedulerError::JobNotFound("nightly".to_string()),
                StatusCode::NOT_FOUND,
            ),
            (
                SchedulerError::PersistError("disk full".to_string()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ] {
            let text = error.to_string();
            let status = create_schedule_status(&error);
            assert_eq!(status, expected, "wrong status for {text}");
            assert_eq!(
                create_schedule_error(status, error).message,
                text,
                "the scheduler's own sentence is what the dialog shows"
            );
        }
    }
}
