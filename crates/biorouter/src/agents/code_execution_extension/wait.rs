//! `code_execution__wait_for`, and the `wait_for()` and `sleep()` functions
//! inside `execute_code` scripts: waiting on a long-running job with no model
//! turn per check.
//!
//! Every model turn re-reads the whole conversation. A session that waited on
//! database jobs by returning to the model after each status check spent a
//! quarter of its input tokens on those checks (118 of 575 requests). Here the
//! host calls the status tool itself, sleeps between checks without the
//! model, and hands back one compact result. See
//! `docs/agent-loop/waiting-on-jobs.md`.
//!
//! The loop ([`run_wait`]) knows nothing about dispatch: each check comes from
//! a [`StatusCheck`], which in production is the same admit-then-dispatch path
//! a script's own tool calls take (`CodeExecutionClient::run_check`), so the
//! permission judge, the boundary refusals, Gate C and the secret guard all
//! apply to every check.

use super::{transfer::TransferSelector, CodeExecutionClient, CollectedArtifacts};
use crate::agents::agent::Agent;
use crate::agents::operation_outcome::{OperationOutcome, OperationStatus};
use crate::privacy::CallCapability;
use crate::tool_monitor::job_status::{state_word_activity, JobActivity};
use crate::tool_monitor::jobs::{self, JobCheck, JobHold, LocalKind};
use futures::future::BoxFuture;
use rmcp::model::JsonObject;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The reserved request names `sleep()` and `wait_for()` send down the
/// script's call channel. A NUL cannot appear in a catalogue tool name.
pub(super) const SLEEP_REQUEST: &str = "\u{0}biorouter.sleep";
pub(super) const WAIT_REQUEST: &str = "\u{0}biorouter.wait_for";
/// The same, for `watch_job()` (`super::watch`).
pub(super) const WATCH_REQUEST: &str = "\u{0}biorouter.watch_job";

/// Whether a request down the script's call channel is one of the host
/// functions above rather than a tool call.
pub(super) fn is_host_request(name: &str) -> bool {
    [SLEEP_REQUEST, WAIT_REQUEST, WATCH_REQUEST].contains(&name)
}

/// `wait_for`'s timeout when none is given, in seconds.
pub(super) const DEFAULT_TIMEOUT_SECS: u64 = 240;
/// The longest one `wait_for` call waits.
///
/// Every wait inside a turn stops by 270 s: this one, one `sleep()`, a
/// script's whole waiting budget, `workspace_watch`, `workspace_send_prompt`
/// waiting for a final message, and `shell_status`. That is the 300 s per-call
/// timeout (`DEFAULT_EXTENSION_TIMEOUT`) less 30 s for the answer, so no wait
/// outlasts a call that has that timeout. Code Execution itself is an
/// in-process platform extension whose `call_tool` is awaited with no timeout
/// (`ExtensionManager::dispatch_tool_call` adds none), and each CHECK a wait
/// makes is an ordinary short call to the status tool. The turn is open while
/// it waits. A user steer or Stop can end the wait early. A longer wait
/// belongs to `watch_job`, which ends the turn.
pub(super) const MAX_TIMEOUT_SECS: u64 = 270;
/// Seconds between checks when none is given.
pub(super) const DEFAULT_MIN_INTERVAL_SECS: u64 = 30;
/// The shortest interval allowed between checks.
pub(super) const MIN_INTERVAL_FLOOR_SECS: u64 = 10;
/// The longest `min_interval` between checks, and the most one interval
/// grows to on a status result's hint. `watch_job` validates its pacing
/// through [`WaitPlan::from_params`] and ends the turn, so its interval keeps
/// this cap even though a wait inside a turn stops by [`MAX_TIMEOUT_SECS`].
pub(super) const MAX_INTERVAL_SECS: u64 = 600;
/// The longest one `sleep()` call may be.
pub(super) const MAX_SLEEP_SECS: u64 = 270;
/// How long one script may spend in `sleep()` and `wait_for()` together.
pub(super) const SCRIPT_WAIT_BUDGET_SECS: u64 = 270;
/// How much of the last status result the model is shown.
pub(super) const MAX_LAST_RESULT_BYTES: usize = 8 * 1024;
/// The most of a job's earlier output ([`DrainedOutput`]) a wait result or a
/// wake message carries, its end kept.
pub(super) const MAX_EARLIER_OUTPUT_BYTES: usize = 8 * 1024;

/// One "second" of waiting. Unit tests of this crate run the same arithmetic
/// on a 10 ms second so they do not sit through real minutes.
pub(super) fn wait_unit() -> Duration {
    if cfg!(test) {
        Duration::from_millis(10)
    } else {
        Duration::from_secs(1)
    }
}

/// A number of seconds, given as a number or a numeric string.
pub(super) fn de_seconds<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => Ok(number.as_f64()),
        Some(Value::String(text)) => {
            text.trim().parse::<f64>().map(Some).map_err(|_| {
                serde::de::Error::custom(format!("`{text}` is not a number of seconds"))
            })
        }
        Some(other) => Err(serde::de::Error::custom(format!(
            "expected a number of seconds, got {other}"
        ))),
    }
}

/// When `wait_for` stops.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum WaitUntilParam {
    /// "inactive" (the default): stop when the result no longer reads as an
    /// active job. "changed": stop when the result changes (timing fields such
    /// as elapsed_seconds or heartbeat_age are ignored).
    Keyword(String),
    /// Stop when the value at the JSON pointer (for example "/status") equals
    /// one of the values (strings compare without regard to case).
    Pointer { pointer: String, values: Vec<Value> },
}

/// Arguments of `code_execution__wait_for` and of `wait_for()` in a script.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(super) struct WaitForParams {
    /// Full name of the status tool to call, server__tool (for example
    /// "cdwagent__CDW-query_job_status").
    pub tool: Option<String>,
    /// ID returned by a background job started in this chat. Use this or `tool`.
    pub job_id: Option<String>,
    /// The named status tool's arguments (for example {"job_id": "abc"}).
    #[serde(default)]
    pub arguments: Option<JsonObject>,
    /// When to stop: omit for "inactive", or "changed", or
    /// {"pointer": "/status", "values": ["completed", "failed"]}.
    #[serde(default)]
    pub until: Option<WaitUntilParam>,
    /// Seconds to wait in all before returning (default 240, at most 270).
    /// On timeout, the wait condition was not met within the wait window.
    /// Zero accepts an immediately ready check without waiting.
    #[serde(default, deserialize_with = "de_seconds")]
    #[schemars(with = "Option<f64>")]
    pub timeout_seconds: Option<f64>,
    /// Seconds between checks (default 30, at least 10). A longer
    /// recommended_poll_seconds, retry_after or poll_after in the status
    /// result is honoured.
    #[serde(default, deserialize_with = "de_seconds")]
    #[schemars(with = "Option<f64>")]
    pub min_interval_seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Until {
    Inactive,
    Changed,
    Pointer { pointer: String, values: Vec<Value> },
}

/// A validated wait.
#[derive(Debug, Clone)]
pub(super) struct WaitPlan {
    pub tool: String,
    pub arguments: JsonObject,
    pub until: Until,
    /// Seconds.
    pub timeout: u64,
    /// Seconds.
    pub min_interval: u64,
}

fn whole_seconds(value: f64, name: &str) -> Result<u64, String> {
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{name} must be a number of seconds, 0 or more"));
    }
    Ok(value.ceil() as u64)
}

impl WaitPlan {
    /// Validate `params`. `max_timeout` is [`MAX_TIMEOUT_SECS`] for the
    /// top-level tool, and what is left of the script's budget inside one.
    pub(super) fn from_params(params: WaitForParams, max_timeout: u64) -> Result<Self, String> {
        let (Some(tool), None) = (&params.tool, &params.job_id) else {
            return Err(JOB_SELECTOR_ERROR.to_string());
        };
        let tool = tool.trim();
        if tool.is_empty() || !tool.contains("__") {
            return Err(format!(
                "wait_for needs `tool`, the status tool's full name as server__tool \
                 (got `{tool}`)"
            ));
        }
        if tool.starts_with(&format!("{}__", super::EXTENSION_NAME))
            || super::is_execute_code_call(tool)
        {
            return Err(
                "wait_for cannot wait on code_execution's own tools by name: use `job_id`"
                    .to_string(),
            );
        }
        if crate::agents::platform_tools::is_platform_tool_name(tool) {
            return Err(super::agent_loop_tool_refusal(tool));
        }
        Self::with_check(tool.to_string(), params, max_timeout)
    }

    fn with_check(tool: String, params: WaitForParams, max_timeout: u64) -> Result<Self, String> {
        let until = match params.until {
            None => Until::Inactive,
            Some(WaitUntilParam::Keyword(word)) => {
                match word.trim().to_ascii_lowercase().as_str() {
                    "" | "inactive" | "not_active" | "finished" | "done" | "terminal" => {
                        Until::Inactive
                    }
                    "changed" | "change" | "any_change" => Until::Changed,
                    other => {
                        return Err(format!(
                            "wait_for's `until` is \"inactive\", \"changed\" or \
                             {{\"pointer\": \"/status\", \"values\": [\"completed\"]}}, not \
                             `{other}`"
                        ))
                    }
                }
            }
            Some(WaitUntilParam::Pointer { pointer, values }) => {
                if !(pointer.is_empty() || pointer.starts_with('/')) {
                    return Err(format!(
                        "wait_for's `until.pointer` is a JSON pointer such as \"/status\", \
                         not `{pointer}`"
                    ));
                }
                if values.is_empty() {
                    return Err("wait_for's `until.values` lists at least one value".to_string());
                }
                Until::Pointer { pointer, values }
            }
        };
        let timeout = match params.timeout_seconds {
            Some(value) => whole_seconds(value, "timeout_seconds")?,
            None => DEFAULT_TIMEOUT_SECS,
        }
        .min(max_timeout);
        let min_interval = match params.min_interval_seconds {
            Some(value) => whole_seconds(value, "min_interval_seconds")?,
            None => DEFAULT_MIN_INTERVAL_SECS,
        }
        .clamp(MIN_INTERVAL_FLOOR_SECS, MAX_INTERVAL_SECS);
        Ok(Self {
            tool,
            arguments: params.arguments.unwrap_or_default(),
            until,
            timeout,
            min_interval,
        })
    }

    /// Seconds to sleep after a check whose result asked for `hint` seconds.
    pub(super) fn interval_after(&self, hint: Option<u64>) -> u64 {
        self.min_interval
            .max(hint.unwrap_or(0))
            .min(MAX_INTERVAL_SECS)
    }
}

const JOB_SELECTOR_ERROR: &str = "wait_for needs exactly one of `tool` and `job_id`";

pub(super) struct ResolvedJob {
    pub id: String,
    pub local: Option<LocalKind>,
    hold: JobHold,
}

impl ResolvedJob {
    pub(super) fn mark_seen(&self, report: &WaitReport) {
        if matches!(
            report.job_state,
            JobState::Completed | JobState::Failed | JobState::Cancelled | JobState::TimedOut
        ) {
            self.hold.mark_seen();
        }
    }
}

pub(super) async fn resolve_job_id(
    session_id: &str,
    mut params: WaitForParams,
    max_timeout: u64,
) -> Result<(WaitPlan, Option<ResolvedJob>), String> {
    let Some(id) = params.job_id.take() else {
        return WaitPlan::from_params(params, max_timeout).map(|plan| (plan, None));
    };
    if params.tool.is_some() {
        return Err(JOB_SELECTOR_ERROR.to_string());
    }
    if params.arguments.is_some() {
        return Err("wait_for uses the job's saved arguments with `job_id`".to_string());
    }
    let hold = jobs::hold(session_id, &id)
        .await
        .ok_or_else(|| "Unknown job ID in this chat.".to_string())?;
    let (plan, local) = match hold.job().check.clone() {
        JobCheck::Dispatched { tool, arguments } => {
            params.tool = Some(tool);
            params.arguments = Some(arguments);
            (WaitPlan::from_params(params, max_timeout)?, None)
        }
        JobCheck::Local(kind) => {
            let plan = WaitPlan::with_check(local_status_tool(kind).into(), params, max_timeout)?;
            (plan, Some(kind))
        }
    };
    Ok((plan, Some(ResolvedJob { id, local, hold })))
}

fn local_status_tool(kind: LocalKind) -> &'static str {
    match kind {
        LocalKind::Tool => "code_execution__tool_job",
        LocalKind::Transfer => "code_execution__transfer_status",
    }
}

pub(super) struct ReadCheck<'a> {
    pub client: &'a CodeExecutionClient,
    pub session_id: &'a str,
    pub cap: CallCapability,
    pub kind: LocalKind,
    pub job_id: &'a str,
    pub collected_artifacts: &'a tokio::sync::Mutex<CollectedArtifacts>,
}

impl StatusCheck for ReadCheck<'_> {
    fn check_observed(&mut self, _: Option<CancellationToken>) -> BoxFuture<'_, ObservedCheck> {
        Box::pin(async {
            let result = match self.kind {
                LocalKind::Tool => {
                    let arguments = JsonObject::from_iter([
                        ("operation_id".into(), json!(self.job_id)),
                        ("action".into(), json!("status")),
                    ]);
                    self.client
                        .handle_tool_job(self.session_id, self.cap, Some(arguments))
                        .await
                }
                LocalKind::Transfer => {
                    let selector = TransferSelector {
                        operation_id: self.job_id.to_string(),
                    };
                    self.client
                        .transfer_lookup(self.session_id, selector, false)
                        .await
                }
            };
            let tool = local_status_tool(self.kind);
            let (_, status) = CodeExecutionClient::read_sub_call_status(tool, &result);
            let (value, _, _) = CodeExecutionClient::completed_sub_call_outcome(
                tool,
                &result,
                self.collected_artifacts,
            )
            .await;
            let error_provenance = value.as_ref().err().and_then(|error| error.provenance);
            ObservedCheck {
                reading: CheckReading {
                    value: value.map_err(|error| error.message),
                    activity: status.activity,
                    hint_secs: status.hint_secs,
                },
                job_state: status.typed_job_state,
                error_provenance,
            }
        })
    }
}

/// What one check returned.
#[derive(Debug, Clone)]
pub(super) struct CheckReading {
    /// The value a script would have been handed, or the check's error.
    pub value: Result<String, String>,
    pub activity: JobActivity,
    pub hint_secs: Option<u64>,
}

pub(super) struct ObservedCheck {
    pub reading: CheckReading,
    pub job_state: Option<JobState>,
    pub error_provenance: Option<super::ErrorProvenance>,
}

/// One status check, as the loop sees it.
pub(super) trait StatusCheck: Send {
    fn check_observed(
        &mut self,
        wait_token: Option<CancellationToken>,
    ) -> BoxFuture<'_, ObservedCheck>;

    fn check(&mut self) -> BoxFuture<'_, CheckReading> {
        Box::pin(async { self.check_observed(None).await.reading })
    }
}

/// The last observed provider state, independent of why the wait returned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobState {
    Active,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
    #[default]
    Unknown,
}

impl From<&OperationOutcome> for JobState {
    fn from(operation: &OperationOutcome) -> Self {
        match operation.status {
            OperationStatus::Queued | OperationStatus::Running => Self::Active,
            OperationStatus::Completed => Self::Completed,
            OperationStatus::Failed
                if operation
                    .error
                    .as_ref()
                    .is_some_and(|error| error.kind == "timeout" || error.code == "timeout") =>
            {
                Self::TimedOut
            }
            OperationStatus::Failed => Self::Failed,
            OperationStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl JobState {
    fn from_legacy(tool: &str, value: &str, activity: JobActivity) -> Self {
        if tool == "developer__shell_status" {
            if activity == JobActivity::Active {
                return Self::Active;
            }
            let exit = value.lines().next().and_then(|line| {
                line.strip_prefix("job ")?
                    .split_once("], status: ")?
                    .1
                    .strip_prefix("exited(")?
                    .split_once(')')?
                    .0
                    .parse::<i32>()
                    .ok()
            });
            return match (activity, exit) {
                (JobActivity::Finished, Some(0)) => Self::Completed,
                (JobActivity::Finished, Some(_)) => Self::Failed,
                _ => Self::Unknown,
            };
        }
        let Ok(json) = serde_json::from_str(value) else {
            return Self::Unknown;
        };
        let parsed = legacy_json_state(&json).unwrap_or_default();
        match (activity, parsed) {
            (JobActivity::Active, Self::Active)
            | (
                JobActivity::Finished,
                Self::Completed | Self::Failed | Self::Cancelled | Self::TimedOut,
            ) => parsed,
            _ => Self::Unknown,
        }
    }

    fn from_legacy_field(value: &Value) -> Self {
        let Some(word) = value.as_str() else {
            return Self::Unknown;
        };
        match word.trim().to_ascii_lowercase().as_str() {
            "complete" | "completed" | "success" | "successful" | "succeeded" | "done" => {
                Self::Completed
            }
            "failed" | "failure" | "error" | "errored" | "rejected" => Self::Failed,
            "cancelled" | "canceled" => Self::Cancelled,
            "timed_out" | "timedout" | "timeout" | "expired" => Self::TimedOut,
            _ if state_word_activity(word) == JobActivity::Active => Self::Active,
            _ => Self::Unknown,
        }
    }
}

fn legacy_json_state(json: &Value) -> Option<JobState> {
    fn agree(mut states: impl Iterator<Item = JobState>) -> Option<JobState> {
        let first = states.next()?;
        Some(if states.all(|state| state == first) {
            first
        } else {
            JobState::Unknown
        })
    }

    match json {
        Value::Object(object) => {
            let direct = ["status", "state", "phase", "job_status", "jobStatus"]
                .into_iter()
                .filter_map(|key| object.get(key))
                .map(JobState::from_legacy_field);
            agree(direct.chain(object.values().filter_map(legacy_json_state)))
        }
        Value::Array(items) => agree(items.iter().filter_map(legacy_json_state)),
        _ => None,
    }
}

/// Why a wait ended.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum WaitEnd {
    /// The result no longer reads as an active job.
    Finished,
    /// The first result named no job state, under `until: "inactive"`.
    NotAJob,
    /// The result changed, under `until: "changed"`.
    Changed,
    /// The pointer's value is one of the values.
    Matched(Value),
    /// The wait window ended before the stop condition was met.
    TimedOut,
    /// A check failed.
    Failed(String),
    /// A user steer arrived.
    Steered,
    /// Stop was pressed.
    Cancelled,
}

#[derive(Debug, Clone)]
pub(super) struct WaitReport {
    pub end: WaitEnd,
    job_state: JobState,
    pub error_provenance: Option<super::ErrorProvenance>,
    pub checks: u32,
    /// In seconds, rounded up.
    pub elapsed_secs: u64,
    pub last: Option<String>,
    /// What the job printed before the last check, for a status tool that
    /// hands its output out once ([`DrainedOutput::earlier`]).
    pub earlier_output: Option<String>,
}

/// What a job printed across the checks of one wait, for a status tool that
/// hands each piece of its output out once.
///
/// The developer shell's `shell_status` returns only what the job printed
/// since the last call, then moves past it
/// (`job_status::hands_out_output_once`). A wait or a watch makes those calls
/// itself, so keeping only the last result threw away everything the job
/// printed before the final check, and a later call of the tool returns
/// "(no new output)": the output was gone. This keeps every check's new
/// output except the latest one, which the last result shows, up to
/// [`MAX_EARLIER_OUTPUT_BYTES`]. The end is kept rather than the start, since
/// a job's last lines say how it went.
#[derive(Debug, Clone, Default)]
pub(super) struct DrainedOutput {
    /// The output of the checks before the latest one.
    earlier: String,
    /// Bytes dropped from the front of `earlier` to keep it in bounds.
    dropped: usize,
    /// The latest check's new output, which its result shows itself.
    latest: Option<String>,
}

impl DrainedOutput {
    /// Take one check's result. Nothing is kept for a tool that does not hand
    /// its output out once.
    pub(super) fn record(&mut self, tool: &str, value: &str) {
        if let Some(previous) = self.latest.take() {
            self.keep(&previous);
        }
        self.latest =
            crate::tool_monitor::job_status::new_output_in(tool, value).map(str::to_string);
    }

    fn keep(&mut self, text: &str) {
        if !self.earlier.is_empty() {
            self.earlier.push('\n');
        }
        self.earlier.push_str(text);
        let excess = self.earlier.len().saturating_sub(MAX_EARLIER_OUTPUT_BYTES);
        if excess == 0 {
            return;
        }
        let mut start = excess;
        while !self.earlier.is_char_boundary(start) {
            start += 1;
        }
        // Start on a whole line when one begins soon after the cut.
        if let Some(newline) = self
            .earlier
            .get(start..)
            .and_then(|rest| rest.find('\n'))
            .filter(|at| *at < 200)
        {
            start += newline + 1;
        }
        self.earlier.drain(..start);
        self.dropped += start;
    }

    /// The output of the checks before the latest one, or `None` when they
    /// printed nothing.
    pub(super) fn earlier(&self) -> Option<String> {
        if self.earlier.trim().is_empty() {
            return None;
        }
        Some(if self.dropped == 0 {
            self.earlier.clone()
        } else {
            format!(
                "[{} earlier bytes not kept]\n{}",
                self.dropped, self.earlier
            )
        })
    }
}

/// The section a wait result or a wake message carries the job's earlier
/// output under.
pub(super) fn earlier_output_section(tool: &str, earlier: &str) -> String {
    format!(
        "Output from the earlier checks ({tool} returns only what is new since its last call, \
         so this is the only copy):\n{earlier}"
    )
}

/// Keys whose values change with the clock, not with the job, so `"changed"`
/// ignores them.
fn is_timing_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "age" | "now" | "time" | "eta" | "eta_seconds" | "timestamp"
    ) || key.ends_with("_age")
        || [
            "elapsed",
            "heartbeat",
            "poll",
            "retry_after",
            "updated_at",
            "checked_at",
            "last_seen",
            "duration",
            "uptime",
            "server_time",
            "remaining",
        ]
        .iter()
        .any(|part| key.contains(part))
}

fn without_timing(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter(|(key, _)| !is_timing_key(key))
                .map(|(key, value)| (key.clone(), without_timing(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_timing).collect()),
        other => other.clone(),
    }
}

/// What `"changed"` compares: the JSON without its timing fields, or the
/// text with its whitespace collapsed.
pub(super) fn comparable(value: &str) -> String {
    match serde_json::from_str::<Value>(value.trim()) {
        Ok(json) => without_timing(&json).to_string(),
        Err(_) => value.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

pub(super) fn pointer_matches(found: &Value, values: &[Value]) -> bool {
    values.iter().any(|wanted| match (found, wanted) {
        (Value::String(found), Value::String(wanted)) => found.eq_ignore_ascii_case(wanted),
        (found, wanted) => found == wanted,
    })
}

fn seconds_up(duration: Duration, unit: Duration) -> u64 {
    let unit = unit.as_nanos().max(1);
    u64::try_from(duration.as_nanos().div_ceil(unit)).unwrap_or(u64::MAX)
}

/// Whether check number `checks` (counted from 1), which returned `value`,
/// ends a wait on `until`. `first` is the comparable form of the first
/// result, kept for `"changed"`; the first check fills it in.
pub(super) fn end_of(
    until: &Until,
    value: &str,
    activity: JobActivity,
    checks: u32,
    first: &mut Option<String>,
) -> Option<WaitEnd> {
    match until {
        Until::Inactive => match activity {
            JobActivity::Active => None,
            JobActivity::Finished => Some(WaitEnd::Finished),
            JobActivity::Unknown if checks == 1 => Some(WaitEnd::NotAJob),
            JobActivity::Unknown => Some(WaitEnd::Finished),
        },
        Until::Changed => {
            let now = comparable(value);
            match first {
                None => {
                    *first = Some(now);
                    None
                }
                Some(first) if *first != now => Some(WaitEnd::Changed),
                Some(_) => None,
            }
        }
        Until::Pointer { pointer, values } => serde_json::from_str::<Value>(value.trim())
            .ok()
            .and_then(|json| json.pointer(pointer).cloned())
            .filter(|found| pointer_matches(found, values))
            .map(WaitEnd::Matched),
    }
}

/// A short form of a status result for a message the model reads later: the
/// JSON without its timing fields, or, when that is still too long, only its
/// top-level scalar fields; text is cut. At most `max_chars` characters, plus
/// a sentence naming the cut.
pub(super) fn compact_state(last: &str, max_chars: usize) -> String {
    fn cut(text: &str, max_chars: usize) -> Option<String> {
        if text.chars().count() <= max_chars {
            return None;
        }
        Some(text.chars().take(max_chars).collect())
    }
    let trimmed = last.trim();
    let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
        // Text keeps its start and its end: the end of a job's output is
        // where it says how it went.
        let count = trimmed.chars().count();
        if count <= max_chars {
            return trimmed.to_string();
        }
        let head_chars = max_chars / 4;
        let head: String = trimmed.chars().take(head_chars).collect();
        let tail: String = trimmed
            .chars()
            .skip(count - (max_chars - head_chars))
            .collect();
        return format!("{head}\n[...]\n{tail}\n(cut; {count} characters in all)");
    };
    let quiet = without_timing(&json);
    let full = quiet.to_string();
    if full.chars().count() <= max_chars {
        return full;
    }
    if let Value::Object(object) = &quiet {
        let mut dropped_nested = false;
        let scalars: serde_json::Map<String, Value> = object
            .iter()
            .filter_map(|(key, value)| match value {
                Value::String(text) => Some((
                    key.clone(),
                    Value::String(
                        cut(text, 200).map_or_else(|| text.clone(), |head| format!("{head}...")),
                    ),
                )),
                Value::Number(_) | Value::Bool(_) | Value::Null => {
                    Some((key.clone(), value.clone()))
                }
                _ => {
                    dropped_nested = true;
                    None
                }
            })
            .collect();
        let short = Value::Object(scalars).to_string();
        if short.chars().count() <= max_chars {
            let what = if dropped_nested {
                "nested fields left out"
            } else {
                "long values cut"
            };
            return format!("{short} ({what})");
        }
    }
    format!(
        "{}... (cut; {} characters in all)",
        cut(&full, max_chars).unwrap_or_default(),
        full.chars().count()
    )
}

/// Call `checker` until the condition, deadline, user steer or Stop.
pub(super) async fn run_wait(
    plan: &WaitPlan,
    checker: &mut dyn StatusCheck,
    unit: Duration,
    cancellation_token: &CancellationToken,
    agent: Option<&Agent>,
) -> WaitReport {
    run_wait_until_steered(plan, checker, unit, cancellation_token, async {
        match agent {
            Some(agent) => agent.user_steer_waiting().await,
            None => std::future::pending().await,
        }
    })
    .await
}

async fn run_wait_until_steered(
    plan: &WaitPlan,
    checker: &mut dyn StatusCheck,
    unit: Duration,
    cancellation_token: &CancellationToken,
    steer: impl Future<Output = ()>,
) -> WaitReport {
    tokio::pin!(steer);
    let started = tokio::time::Instant::now();
    let deadline = started + unit * u32::try_from(plan.timeout).unwrap_or(u32::MAX);
    let mut checks = 0u32;
    let mut first: Option<String> = None;
    let mut last: Option<String> = None;
    let mut output = DrainedOutput::default();
    let mut job_state = JobState::Unknown;
    let check_token = cancellation_token.child_token();
    let _check_guard = check_token.clone().drop_guard();
    let report =
        |end, checks, last, job_state, error_provenance, output: &DrainedOutput| WaitReport {
            end,
            job_state,
            error_provenance,
            checks,
            elapsed_secs: seconds_up(started.elapsed(), unit),
            last,
            earlier_output: output.earlier(),
        };
    loop {
        // A zero window can still use an immediately ready first check.
        let immediate = plan.timeout == 0 && checks == 0;
        let observed = tokio::select! {
            biased;
            () = cancellation_token.cancelled() => {
                return report(WaitEnd::Cancelled, checks, last, job_state, None, &output)
            }
            () = &mut steer => {
                return report(WaitEnd::Steered, checks, last, job_state, None, &output)
            }
            () = tokio::time::sleep_until(deadline), if !immediate => {
                return report(WaitEnd::TimedOut, checks, last, job_state, None, &output)
            }
            observed = checker.check_observed(Some(check_token.clone())) => observed,
            () = std::future::ready(()), if immediate => {
                return report(WaitEnd::TimedOut, checks, last, job_state, None, &output)
            }
        };
        checks += 1;
        let reading = observed.reading;
        let value = match reading.value {
            Ok(value) => value,
            Err(error) => {
                job_state = observed.job_state.unwrap_or_default();
                return report(
                    WaitEnd::Failed(error),
                    checks,
                    last,
                    job_state,
                    observed.error_provenance,
                    &output,
                );
            }
        };
        job_state = observed
            .job_state
            .unwrap_or_else(|| JobState::from_legacy(&plan.tool, &value, reading.activity));
        output.record(&plan.tool, &value);
        last = Some(value.clone());
        if let Some(end) = end_of(&plan.until, &value, reading.activity, checks, &mut first) {
            return report(end, checks, last, job_state, None, &output);
        }
        let interval = unit * u32::try_from(plan.interval_after(reading.hint_secs)).unwrap_or(1);
        let next = tokio::time::Instant::now() + interval;
        tokio::select! {
            biased;
            () = cancellation_token.cancelled() => {
                return report(WaitEnd::Cancelled, checks, last, job_state, None, &output)
            }
            () = &mut steer => {
                return report(WaitEnd::Steered, checks, last, job_state, None, &output)
            }
            () = tokio::time::sleep_until(next.min(deadline)) => {}
        }
        if next >= deadline || tokio::time::Instant::now() >= deadline {
            return report(WaitEnd::TimedOut, checks, last, job_state, None, &output);
        }
    }
}

pub(super) fn duration_words(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min {} s", seconds / 60, seconds % 60)
    }
}

/// `last`, the last result of `tool`, cut to [`MAX_LAST_RESULT_BYTES`]: its
/// start and its end, since the end of a job's output is where it says how it
/// went.
pub(super) fn shown_result(tool: &str, last: &str) -> String {
    if last.len() <= MAX_LAST_RESULT_BYTES {
        return last.to_string();
    }
    let mut head_end = MAX_LAST_RESULT_BYTES / 4;
    while !last.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = last.len() - (MAX_LAST_RESULT_BYTES - MAX_LAST_RESULT_BYTES / 4);
    while !last.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let again = if crate::tool_monitor::job_status::hands_out_output_once(tool) {
        ""
    } else {
        " Call the status tool directly to read all of it."
    };
    format!(
        "{}\n[...]\n{}\n(The result is {} bytes; its first {head_end} and last {} are shown.{again})",
        last.get(..head_end).unwrap_or_default(),
        last.get(tail_start..).unwrap_or_default(),
        last.len(),
        last.len() - tail_start,
    )
}

pub(super) fn checks_words(checks: u32) -> String {
    if checks == 1 {
        "1 check".to_string()
    } else {
        format!("{checks} checks")
    }
}

/// What the model is told. `Err` for a failed or cancelled wait. `watching`
/// is the id of this chat's live `watch_job` watch of the same call, if any:
/// a timeout then tells the model to end its turn rather than offering a
/// second watch.
pub(super) fn report_text(
    plan: &WaitPlan,
    report: &WaitReport,
    watching: Option<&str>,
) -> Result<String, String> {
    let over = format!(
        "{} over {}",
        checks_words(report.checks),
        duration_words(report.elapsed_secs)
    );
    let headline = match &report.end {
        WaitEnd::Finished if report.job_state == JobState::Unknown => {
            format!("wait_for stopped without confirming the job's outcome ({over}).")
        }
        WaitEnd::Finished => format!("wait_for: the job is no longer active ({over})."),
        WaitEnd::Changed => format!("wait_for: the result changed ({over})."),
        WaitEnd::Matched(value) => format!(
            "wait_for: {} is {} ({over}).",
            match &plan.until {
                Until::Pointer { pointer, .. } => pointer.as_str(),
                _ => "the value",
            },
            shown_result(&plan.tool, &value.to_string()),
        ),
        WaitEnd::NotAJob => format!(
            "wait_for stopped after one check: the result of {} does not name a job state (no \
             status, state or phase field reading queued, running, completed and so on). To \
             wait on this result, call wait_for again with until: \"changed\" or until: \
             {{\"pointer\": \"/field\", \"values\": [...]}}.",
            plan.tool
        ),
        WaitEnd::TimedOut if report.job_state != JobState::Active => format!(
            "wait_for timed out after {} ({}): the wait condition was not met.",
            duration_words(report.elapsed_secs),
            checks_words(report.checks)
        ),
        WaitEnd::TimedOut => match watching {
            Some(id) => format!(
                "wait_for timed out after {} ({}): the job is still running. {id} already \
                 watches this job, so end your turn now: this chat resumes by itself when it \
                 finishes. Do not check the job again meanwhile.",
                duration_words(report.elapsed_secs),
                checks_words(report.checks)
            ),
            None => super::job_watch::advice(format!(
                "wait_for timed out after {} ({}): the job is still running. Call \
                 code_execution__wait_for again with the same arguments to keep waiting (one \
                 model turn per wait instead of one per check), or code_execution__watch_job \
                 and end your turn to be woken when it finishes (no model turn until then).",
                duration_words(report.elapsed_secs),
                checks_words(report.checks)
            )),
        },
        WaitEnd::Failed(error) => {
            return Err(format!(
                "wait_for stopped: check {} of {} failed ({over}): {error}",
                report.checks, plan.tool
            ))
        }
        WaitEnd::Steered => format!("wait_for: a user message ended the wait ({over})."),
        WaitEnd::Cancelled => return Err("wait_for was cancelled".to_string()),
    };
    let mut text = headline;
    let job_state = match report.job_state {
        JobState::Active => "active",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
        JobState::TimedOut => "timed_out",
        JobState::Unknown => "unknown",
    };
    text.push_str(&format!("\nJob state: {job_state}."));
    if let Some(earlier) = &report.earlier_output {
        text.push('\n');
        text.push_str(&earlier_output_section(&plan.tool, earlier));
    }
    if let Some(last) = &report.last {
        text.push_str(&format!(
            "\nLast result of {}:\n{}",
            plan.tool,
            shown_result(&plan.tool, last)
        ));
    }
    Ok(text)
}

#[derive(Debug, Serialize)]
pub(super) struct WireReport<'a> {
    state: &'static str,
    job_state: JobState,
    results_ready: bool,
    checks: u32,
    elapsed_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value_preview: Option<String>,
    last_result: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_result_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_result_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    earlier_output: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    watch_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    check_error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    check_error_provenance: Option<super::ErrorProvenance>,
}

pub(super) fn wire_report<'a>(
    plan: &WaitPlan,
    report: &'a WaitReport,
    watching: Option<&'a str>,
    error: Option<&'a str>,
    compact: bool,
) -> WireReport<'a> {
    let (state, value) = match &report.end {
        WaitEnd::Finished => ("finished", None),
        WaitEnd::Changed => ("changed", None),
        WaitEnd::Matched(value) => ("matched", Some(value)),
        WaitEnd::NotAJob => ("not_a_job", None),
        WaitEnd::TimedOut => ("timed_out", None),
        WaitEnd::Failed(_) => ("check_failed", None),
        WaitEnd::Steered => ("steered", None),
        WaitEnd::Cancelled => ("cancelled", None),
    };
    let last_result_preview = report
        .last
        .as_deref()
        .filter(|last| compact && last.len() > MAX_LAST_RESULT_BYTES)
        .map(|last| shown_result(&plan.tool, last));
    let last_result_truncated = compact.then_some(last_result_preview.is_some());
    let last_result = match (report.last.as_deref(), &last_result_preview) {
        (Some(last), None) => {
            serde_json::from_str(last.trim()).unwrap_or_else(|_| Value::String(last.into()))
        }
        _ => Value::Null,
    };
    let value_preview = value.filter(|_| compact).and_then(|matched| {
        let json = matched.to_string();
        (json.len() > MAX_LAST_RESULT_BYTES).then(|| shown_result(&plan.tool, &json))
    });
    let value_truncated = value_preview.is_some();
    WireReport {
        state,
        job_state: report.job_state,
        results_ready: report.job_state == JobState::Completed
            && matches!(
                report.end,
                WaitEnd::Finished | WaitEnd::Changed | WaitEnd::Matched(_)
            ),
        checks: report.checks,
        elapsed_seconds: report.elapsed_secs,
        value: value.filter(|_| !value_truncated),
        value_truncated: value_truncated.then_some(true),
        value_preview,
        last_result,
        last_result_preview,
        last_result_truncated,
        earlier_output: report.earlier_output.as_deref(),
        watch_id: watching.filter(|_| report.end == WaitEnd::TimedOut),
        check_error: error,
        check_error_provenance: report.error_provenance,
    }
}

pub(super) fn report_json(
    plan: &WaitPlan,
    report: &WaitReport,
    watching: Option<&str>,
) -> Result<String, String> {
    let error = match report.end {
        WaitEnd::Failed(_) | WaitEnd::Cancelled => report_text(plan, report, None).err(),
        _ => None,
    };
    serde_json::to_string(&wire_report(
        plan,
        report,
        watching,
        error.as_deref(),
        false,
    ))
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    struct Scripted {
        readings: Vec<CheckReading>,
        calls: Arc<AtomicU32>,
        at: Vec<tokio::time::Instant>,
    }

    impl Scripted {
        fn new(readings: Vec<CheckReading>) -> Self {
            Self {
                readings,
                calls: Arc::new(AtomicU32::new(0)),
                at: Vec::new(),
            }
        }
    }

    impl StatusCheck for Scripted {
        fn check_observed(&mut self, _: Option<CancellationToken>) -> BoxFuture<'_, ObservedCheck> {
            Box::pin(async move {
                let index = self.calls.fetch_add(1, Ordering::SeqCst) as usize;
                self.at.push(tokio::time::Instant::now());
                ObservedCheck {
                    reading: self.readings[index.min(self.readings.len() - 1)].clone(),
                    job_state: None,
                    error_provenance: None,
                }
            })
        }
    }

    fn reading(value: Value, activity: JobActivity, hint: Option<u64>) -> CheckReading {
        CheckReading {
            value: Ok(value.to_string()),
            activity,
            hint_secs: hint,
        }
    }

    fn plan(until: Until, timeout: u64, min_interval: u64) -> WaitPlan {
        WaitPlan {
            tool: "fixture__status".into(),
            arguments: JsonObject::new(),
            until,
            timeout,
            min_interval,
        }
    }

    const UNIT: Duration = Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn stops_when_the_job_is_no_longer_active() {
        let mut checker = Scripted::new(vec![
            reading(json!({"phase": "queued"}), JobActivity::Active, None),
            reading(json!({"phase": "executing"}), JobActivity::Active, None),
            reading(json!({"phase": "completed"}), JobActivity::Finished, None),
        ]);
        let plan = plan(Until::Inactive, 240, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::Finished);
        assert_eq!(report.checks, 3);
        assert_eq!(report.elapsed_secs, 60);
        let text = report_text(&plan, &report, None).unwrap();
        assert!(
            text.contains("no longer active (3 checks over 1 min 0 s)"),
            "{text}"
        );
        assert!(text.contains("\"completed\""), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn stops_when_the_result_changes_ignoring_timing_fields() {
        let mut checker = Scripted::new(vec![
            reading(
                json!({"rows": 0, "elapsed_seconds": 1}),
                JobActivity::Unknown,
                None,
            ),
            reading(
                json!({"rows": 0, "elapsed_seconds": 31}),
                JobActivity::Unknown,
                None,
            ),
            reading(
                json!({"rows": 5, "elapsed_seconds": 61}),
                JobActivity::Unknown,
                None,
            ),
        ]);
        let plan = plan(Until::Changed, 240, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::Changed);
        assert_eq!(report.checks, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn stops_on_a_pointer_value() {
        let mut checker = Scripted::new(vec![
            reading(
                json!({"job": {"status": "RUNNING"}}),
                JobActivity::Active,
                None,
            ),
            reading(
                json!({"job": {"status": "Done"}}),
                JobActivity::Finished,
                None,
            ),
        ]);
        let plan = plan(
            Until::Pointer {
                pointer: "/job/status".into(),
                values: vec![json!("done"), json!("failed")],
            },
            240,
            10,
        );
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::Matched(json!("Done")));
        let script = report_json(&plan, &report, None).unwrap();
        let script: Value = serde_json::from_str(&script).unwrap();
        assert_eq!(script["state"], "matched");
        assert_eq!(script["last_result"]["job"]["status"], "Done");
    }

    #[tokio::test(start_paused = true)]
    async fn times_out_while_the_job_is_still_running() {
        let mut checker = Scripted::new(vec![reading(
            json!({"status": "running"}),
            JobActivity::Active,
            None,
        )]);
        let plan = plan(Until::Inactive, 100, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::TimedOut);
        // Checks at 0, 30, 60 and 90. The deadline starts no new check.
        assert_eq!(report.checks, 4);
        assert_eq!(report.elapsed_secs, 100);
        let text = report_text(&plan, &report, None).unwrap();
        assert!(text.contains("still running"), "{text}");
        assert!(text.contains("call") || text.contains("Call"), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn wait_deadline_interrupts_an_in_flight_check_without_cancelling_its_parent() {
        struct PendingCheck {
            calls: usize,
            token: Option<CancellationToken>,
        }

        impl StatusCheck for PendingCheck {
            fn check_observed(
                &mut self,
                token: Option<CancellationToken>,
            ) -> BoxFuture<'_, ObservedCheck> {
                self.calls += 1;
                if self.calls == 1 {
                    return Box::pin(std::future::ready(ObservedCheck {
                        reading: reading(json!({"state": "running"}), JobActivity::Active, None),
                        job_state: None,
                        error_provenance: None,
                    }));
                }
                self.token = token;
                Box::pin(std::future::pending())
            }
        }

        let mut checker = PendingCheck {
            calls: 0,
            token: None,
        };
        let parent = CancellationToken::new();
        let plan = plan(Until::Inactive, 15, 10);
        let report = run_wait(&plan, &mut checker, UNIT, &parent, None).await;
        assert_eq!(checker.calls, 2);
        assert_eq!(report.checks, 1);
        assert_eq!(report.elapsed_secs, 15);
        assert_eq!(report.end, WaitEnd::TimedOut);
        assert_eq!(report.job_state, JobState::Active);
        assert!(checker.token.unwrap().is_cancelled());
        assert!(!parent.is_cancelled());
    }

    #[tokio::test(start_paused = true)]
    async fn honours_a_longer_recommended_poll_interval() {
        let mut checker = Scripted::new(vec![
            reading(json!({"status": "running"}), JobActivity::Active, Some(60)),
            reading(json!({"status": "running"}), JobActivity::Active, Some(5)),
            reading(json!({"status": "done"}), JobActivity::Finished, None),
        ]);
        let plan = plan(Until::Inactive, 240, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::Finished);
        let gaps: Vec<u64> = checker
            .at
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_secs())
            .collect();
        assert_eq!(
            gaps,
            vec![60, 30],
            "a shorter hint never goes below the minimum"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stop_interrupts_the_wait_promptly() {
        let mut checker = Scripted::new(vec![reading(
            json!({"status": "running"}),
            JobActivity::Active,
            None,
        )]);
        let plan = plan(Until::Inactive, 240, 60);
        let token = CancellationToken::new();
        let stopper = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            stopper.cancel();
        });
        let started = tokio::time::Instant::now();
        let report = run_wait(&plan, &mut checker, UNIT, &token, None).await;
        assert_eq!(report.end, WaitEnd::Cancelled);
        assert_eq!(started.elapsed(), Duration::from_secs(5));
        assert!(report_text(&plan, &report, None).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_result_with_no_job_state_stops_after_one_check() {
        let mut checker = Scripted::new(vec![reading(
            json!({"rows": 3}),
            JobActivity::Unknown,
            None,
        )]);
        let plan = plan(Until::Inactive, 240, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.end, WaitEnd::NotAJob);
        assert_eq!(report.checks, 1);
        assert!(report_text(&plan, &report, None)
            .unwrap()
            .contains("until: \"changed\""));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_ends_the_wait_as_an_error() {
        let mut checker = Scripted::new(vec![CheckReading {
            value: Err("Tool error from fixture__status: not found".into()),
            activity: JobActivity::Unknown,
            hint_secs: None,
        }]);
        let plan = plan(Until::Inactive, 240, 30);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        let error = report_text(&plan, &report, None).unwrap_err();
        assert!(
            error.contains("check 1 of fixture__status failed"),
            "{error}"
        );
        let wire: Value =
            serde_json::from_str(&report_json(&plan, &report, None).unwrap()).unwrap();
        assert_eq!(wire["state"], "check_failed");
        assert_eq!(wire["job_state"], "unknown");
        assert_eq!(wire["results_ready"], false);
        assert_eq!(wire["check_error"], error);
    }

    fn params(value: Value) -> WaitForParams {
        serde_json::from_value(value).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn lifecycle_reports_distinguish_job_timeout_from_wait_timeout() {
        for (value, activity, timeout, expected_state, expected_job_state, ready) in [
            (
                json!({"status": "timed_out"}),
                JobActivity::Finished,
                60,
                "finished",
                "timed_out",
                false,
            ),
            (
                json!({"status": "running"}),
                JobActivity::Active,
                0,
                "timed_out",
                "active",
                false,
            ),
            (
                json!({"status": "finished"}),
                JobActivity::Finished,
                60,
                "finished",
                "unknown",
                false,
            ),
            (
                json!({"status": "completed", "phase": "failed"}),
                JobActivity::Finished,
                60,
                "finished",
                "unknown",
                false,
            ),
            (
                json!({"job": {"status": "completed"}}),
                JobActivity::Finished,
                60,
                "finished",
                "completed",
                true,
            ),
        ] {
            let plan = plan(Until::Inactive, timeout, 30);
            let mut checker = Scripted::new(vec![reading(value, activity, None)]);
            let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
            let wire = serde_json::to_value(wire_report(&plan, &report, None, None, true)).unwrap();
            assert_eq!(wire["state"], expected_state);
            assert_eq!(wire["job_state"], expected_job_state);
            assert_eq!(wire["results_ready"], ready);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn pointer_match_can_return_while_the_job_is_active() {
        let plan = plan(
            Until::Pointer {
                pointer: "/progress".into(),
                values: vec![json!(50)],
            },
            60,
            30,
        );
        let mut checker = Scripted::new(vec![reading(
            json!({"status": "running", "progress": 50}),
            JobActivity::Active,
            None,
        )]);
        let report = run_wait(&plan, &mut checker, UNIT, &CancellationToken::new(), None).await;
        let wire = serde_json::to_value(wire_report(&plan, &report, None, None, true)).unwrap();
        assert_eq!(wire["state"], "matched");
        assert_eq!(wire["value"], 50);
        assert_eq!(wire["job_state"], "active");
        assert_eq!(wire["results_ready"], false);
    }

    #[test]
    fn typed_provider_timeout_uses_validated_error_fields() {
        for (kind, code, expected) in [
            ("timeout", "job_deadline", JobState::TimedOut),
            ("tool_failure", "timeout", JobState::TimedOut),
            ("tool_failure", "job_failed", JobState::Failed),
        ] {
            let wire = json!({
                "version": 1,
                "id": "synthetic-operation",
                "status": "failed",
                "error": {
                    "kind": kind, "code": code,
                    "message": "Synthetic operation timeout.",
                    "retryable": false
                }
            });
            let operation = OperationOutcome::from_value(&wire).unwrap();
            assert_eq!(operation.status, OperationStatus::Failed);
            assert_eq!(JobState::from(&operation), expected);
        }
    }

    #[test]
    fn legacy_readiness_requires_agreement_across_present_status_fields() {
        for payload in [
            json!({"status": "unrecognized", "state": "completed"}),
            json!({"status": "completed", "phase": null}),
            json!({"status": "completed", "job": {"phase": "running"}}),
            json!({"status": "completed", "job": {"status": "new_provider_state"}}),
            json!({"job": {"status": "completed", "attempts": [{"state": "failed"}]}}),
        ] {
            assert_eq!(
                JobState::from_legacy(
                    "fixture__status",
                    &payload.to_string(),
                    JobActivity::Finished
                ),
                JobState::Unknown,
                "{payload}"
            );
        }
        let agreed = json!({"status": "completed", "job": {"phase": "succeeded"}, "rows": 10});
        assert_eq!(
            JobState::from_legacy(
                "fixture__status",
                &agreed.to_string(),
                JobActivity::Finished
            ),
            JobState::Completed
        );
    }

    #[test]
    fn plans_apply_defaults_floors_and_caps() {
        let plan = WaitPlan::from_params(
            params(json!({"tool": "fixture__status", "arguments": {"job_id": "a"}})),
            MAX_TIMEOUT_SECS,
        )
        .unwrap();
        assert_eq!(plan.timeout, DEFAULT_TIMEOUT_SECS);
        assert_eq!(plan.min_interval, DEFAULT_MIN_INTERVAL_SECS);
        assert_eq!(plan.until, Until::Inactive);

        let plan = WaitPlan::from_params(
            params(json!({"tool": "fixture__status", "timeout_seconds": 9999,
                          "min_interval_seconds": "2"})),
            MAX_TIMEOUT_SECS,
        )
        .unwrap();
        assert_eq!(plan.timeout, MAX_TIMEOUT_SECS);
        assert_eq!(plan.min_interval, MIN_INTERVAL_FLOOR_SECS);

        // The interval has its own, longer cap: a watch shares this
        // validation and ends the turn.
        let plan = WaitPlan::from_params(
            params(json!({"tool": "fixture__status", "min_interval_seconds": 9999})),
            MAX_TIMEOUT_SECS,
        )
        .unwrap();
        assert_eq!(plan.min_interval, MAX_INTERVAL_SECS);
        assert_eq!(plan.interval_after(Some(9999)), MAX_INTERVAL_SECS);

        let inside_a_script =
            WaitPlan::from_params(params(json!({"tool": "fixture__status"})), 90).unwrap();
        assert_eq!(inside_a_script.timeout, 90);
    }

    #[tokio::test]
    async fn wait_rejects_missing_conflicting_and_unknown_job_selectors() {
        for (input, error) in [
            (json!({}), "exactly one"),
            (
                json!({"tool": "fixture__status", "job_id": "job-1"}),
                "exactly one",
            ),
            (
                json!({"job_id": "job-1", "arguments": {"job_id": "job-2"}}),
                "arguments",
            ),
            (json!({"job_id": "job-unknown"}), "Unknown"),
        ] {
            match resolve_job_id("wait-test-session", params(input), MAX_TIMEOUT_SECS).await {
                Ok(_) => panic!("invalid selector accepted"),
                Err(message) => assert!(message.contains(error), "{message}"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn typed_steer_ends_wait_and_keeps_last_status() {
        let mut checker = Scripted::new(vec![reading(
            json!({"status": "running"}),
            JobActivity::Active,
            None,
        )]);
        let plan = plan(Until::Inactive, 240, 30);
        let parent = CancellationToken::new();
        let report = run_wait_until_steered(
            &plan,
            &mut checker,
            UNIT,
            &parent,
            tokio::time::sleep(Duration::from_secs(5)),
        )
        .await;
        assert_eq!(report.end, WaitEnd::Steered);
        assert_eq!(report.checks, 1);
        assert_eq!(report.elapsed_secs, 5);
        assert_eq!(report.job_state, JobState::Active);
        assert!(!parent.is_cancelled());
        let wire = serde_json::to_value(wire_report(&plan, &report, None, None, true)).unwrap();
        assert_eq!(wire["state"], "steered");
        assert_eq!(wire["last_result"]["status"], "running");
    }

    #[test]
    fn plans_refuse_what_they_cannot_wait_on() {
        for tool in [
            "status",
            "code_execution__execute_code",
            "code_execution__wait_for",
            "platform__manage_schedule",
        ] {
            assert!(
                WaitPlan::from_params(params(json!({"tool": tool})), MAX_TIMEOUT_SECS).is_err(),
                "{tool}"
            );
        }
        assert!(WaitPlan::from_params(
            params(json!({"tool": "a__b", "until": "eventually"})),
            MAX_TIMEOUT_SECS
        )
        .is_err());
        assert!(WaitPlan::from_params(
            params(json!({"tool": "a__b", "until": {"pointer": "status", "values": ["x"]}})),
            MAX_TIMEOUT_SECS
        )
        .is_err());
        let changed = WaitPlan::from_params(
            params(json!({"tool": "a__b", "until": "changed"})),
            MAX_TIMEOUT_SECS,
        )
        .unwrap();
        assert_eq!(changed.until, Until::Changed);
    }

    #[test]
    fn compact_state_drops_timing_then_nesting_then_cuts() {
        let short = json!({"status": "running", "elapsed_seconds": 40, "job_id": "a"}).to_string();
        // Compared as JSON: key order follows serde_json's build features.
        let compact: Value = serde_json::from_str(&compact_state(&short, 200)).unwrap();
        assert_eq!(compact, json!({"job_id": "a", "status": "running"}));
        let nested =
            json!({"status": "done", "rows": 3, "sample": {"a": "x".repeat(400)}}).to_string();
        let compact = compact_state(&nested, 100);
        assert!(compact.contains(r#""status":"done""#), "{compact}");
        assert!(compact.ends_with("(nested fields left out)"), "{compact}");
        let text = "line ".repeat(100);
        let compact = compact_state(&text, 50);
        assert!(compact.starts_with("line line"), "{compact}");
        assert!(compact.contains("characters in all"), "{compact}");
        assert!(compact.chars().count() < 100, "{compact}");
    }

    #[test]
    fn long_last_results_are_cut_for_the_model() {
        let plan = plan(Until::Inactive, 240, 30);
        let report = WaitReport {
            end: WaitEnd::Finished,
            job_state: JobState::Completed,
            error_provenance: None,
            checks: 1,
            elapsed_secs: 0,
            last: Some(format!("start{}end", "x".repeat(MAX_LAST_RESULT_BYTES * 2))),
            earlier_output: None,
        };
        let text = report_text(&plan, &report, None).unwrap();
        assert!(text.len() < MAX_LAST_RESULT_BYTES + 400);
        assert!(text.contains("Call the status tool directly"), "{text}");
        let top = serde_json::to_value(wire_report(&plan, &report, None, None, true)).unwrap();
        assert!(top["last_result"].is_null());
        assert_eq!(top["last_result_truncated"], true);
        assert!(top["last_result_preview"]
            .as_str()
            .unwrap()
            .contains("[...]"));
        let script: Value =
            serde_json::from_str(&report_json(&plan, &report, None).unwrap()).unwrap();
        assert_eq!(script["last_result"].as_str(), report.last.as_deref());
        assert!(script.get("last_result_preview").is_none());
        assert!(script.get("last_result_truncated").is_none());
        // The start and the end are both kept.
        assert!(
            text.contains("Last result of fixture__status:\nstart"),
            "{text}"
        );
        assert!(text.contains("xend\n(The result is"), "{text}");
        // A tool that hands its output out once cannot return it again.
        let shell = shown_result(
            "developer__shell_status",
            &"y".repeat(MAX_LAST_RESULT_BYTES * 2),
        );
        assert!(!shell.contains("Call the status tool directly"), "{shell}");
    }

    fn shell_check(status: &str, body: &str) -> CheckReading {
        CheckReading {
            value: Ok(format!(
                "job job-1 [make], status: {status} (5s elapsed)\nnew output since last check:\n{body}"
            )),
            activity: if status == "running" {
                JobActivity::Active
            } else {
                JobActivity::Finished
            },
            hint_secs: None,
        }
    }

    /// `shell_status` hands each piece of output out once, so a wait keeps
    /// what every check returned: the model sees what the job printed, not
    /// only the last check's share of it.
    #[tokio::test(start_paused = true)]
    async fn a_wait_keeps_the_output_each_check_drained() {
        let mut checker = Scripted::new(vec![
            shell_check("running", "compiling a"),
            shell_check("running", "compiling b"),
            shell_check("running", "(no new output)"),
            shell_check("exited 1", "error: b failed"),
        ]);
        let mut shell_plan = plan(Until::Inactive, 240, 30);
        shell_plan.tool = "developer__shell_status".into();
        let report = run_wait(
            &shell_plan,
            &mut checker,
            UNIT,
            &CancellationToken::new(),
            None,
        )
        .await;
        assert_eq!(report.end, WaitEnd::Finished);
        assert_eq!(
            report.earlier_output.as_deref(),
            Some("compiling a\ncompiling b")
        );
        let text = report_text(&shell_plan, &report, None).unwrap();
        let earlier = text.find("compiling a").expect("the first check's output");
        let last = text
            .find("error: b failed")
            .expect("the last check's output");
        assert!(earlier < last, "in the order the job printed it: {text}");
        assert!(text.contains("so this is the only copy"), "{text}");

        let script: Value =
            serde_json::from_str(&report_json(&shell_plan, &report, None).unwrap()).unwrap();
        assert_eq!(script["earlier_output"], "compiling a\ncompiling b");

        // A tool whose every result is whole keeps nothing extra.
        let mut checker = Scripted::new(vec![
            reading(
                json!({"status": "running", "log": "a"}),
                JobActivity::Active,
                None,
            ),
            reading(
                json!({"status": "done", "log": "a b"}),
                JobActivity::Finished,
                None,
            ),
        ]);
        let other = plan(Until::Inactive, 240, 30);
        let report = run_wait(&other, &mut checker, UNIT, &CancellationToken::new(), None).await;
        assert_eq!(report.earlier_output, None);
    }

    /// The kept output is bounded, and keeps its end.
    #[test]
    fn drained_output_keeps_the_end_within_its_bound() {
        let tool = "developer__shell_status";
        let check = |body: &str| {
            format!("job job-1 [make], status: running (5s elapsed)\nnew output since last check:\n{body}")
        };
        let mut output = DrainedOutput::default();
        for n in 0..2000 {
            output.record(tool, &check(&format!("line {n}")));
        }
        output.record(tool, &check("(no new output)"));
        let earlier = output.earlier().unwrap();
        assert!(
            earlier.len() < MAX_EARLIER_OUTPUT_BYTES + 100,
            "{}",
            earlier.len()
        );
        assert!(earlier.starts_with('['), "says what was dropped: {earlier}");
        assert!(
            earlier.contains("earlier bytes not kept]\nline "),
            "{earlier}"
        );
        assert!(earlier.ends_with("line 1999"), "{earlier}");
    }
}
