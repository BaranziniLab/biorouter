use crate::agents::tool_errors::{InnerRefusal, ToolErrorKind};
use crate::config::BioRouterMode;
use crate::conversation::message::{Message, ToolRequest};
use crate::mcp_utils::ToolResult;
use crate::tool_inspection::{InspectionAction, InspectionResult, ToolInspector};
use anyhow::Result;
use async_trait::async_trait;
use rmcp::model::{CallToolRequestParams, CallToolResult, Role};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

pub mod job_status;
pub(crate) mod jobs;
pub mod poll_pacing;

/// Inspector name used by the repetition guard; the agent keys the honest
/// "repetition, not user decline" deny message off this.
pub const REPETITION_INSPECTOR_NAME: &str = "repetition";

/// Finding id for the hard stop (the call is denied).
pub const REPETITION_HARD_FINDING_ID: &str = "REP-001";

/// Finding id for the non-blocking soft warning (the call still runs, but the
/// model is told it is repeating itself) — BR-29.
pub const REPETITION_SOFT_FINDING_ID: &str = "REP-002";

/// BR-30 near-duplicate ("arg-tweak") repetition, soft stage.
pub const REPETITION_NEAR_DUP_SOFT_FINDING_ID: &str = "REP-003";
/// BR-30 near-duplicate ("arg-tweak") repetition, hard stage.
pub const REPETITION_NEAR_DUP_HARD_FINDING_ID: &str = "REP-004";
/// BR-30 A/B/A/B oscillation, soft stage.
pub const REPETITION_OSCILLATION_SOFT_FINDING_ID: &str = "REP-005";
/// BR-30 A/B/A/B oscillation, hard stage.
pub const REPETITION_OSCILLATION_HARD_FINDING_ID: &str = "REP-006";
/// BR-31 repeated-failing-result guard, hard stage: the next call to a tool that
/// has already failed the same way `hard_stop_at` times in a row is denied.
pub const FAILURE_LOOP_HARD_FINDING_ID: &str = "REP-007";

/// Nth consecutive *near*-identical call to the same tool that earns a
/// non-blocking warning.
pub const DEFAULT_NEAR_DUP_SOFT_WARN: u32 = 4;
/// Nth call of an `A/B/A/B` alternation that earns a non-blocking warning
/// (4 = two full cycles, the same trigger OpenHands' `StuckDetector` uses).
pub const DEFAULT_OSCILLATION_SOFT_WARN: u32 = 4;
/// Persistent near-duplicate or alternating calls without a changed result stop
/// after the model has had another full warning window to recover.
pub const DEFAULT_SEMANTIC_HARD_STOP: u32 = 8;
/// How similar two normalized argument sets must be to count as "the same call
/// with a tweak". Deliberately high: a different filename or a different numeric
/// range scores far below this, so ordinary iteration over distinct inputs does
/// not trip the detector.
pub const DEFAULT_ARG_SIMILARITY_THRESHOLD: f32 = 0.9;

/// BR-31: Nth consecutive failure of the same tool with the same error that earns
/// a first, hedged nudge.
pub const DEFAULT_FAILURE_SOFT_WARN: u32 = 3;
/// BR-31: Nth consecutive identical failure that escalates the nudge to
/// "you are not making progress; change approach or ask the user".
pub const DEFAULT_FAILURE_ESCALATE_WARN: u32 = 5;
/// BR-31: Nth consecutive identical failure after which the *next* call to that
/// tool is denied outright.
pub const DEFAULT_FAILURE_HARD_STOP: u32 = 6;
/// BR-31: how similar two normalized error signatures must be to count as "the
/// same failure". Lower than the argument threshold because two runs of one
/// failing command produce near-identical prose, and because the signature is
/// already normalized (case, whitespace, digit runs).
pub const DEFAULT_ERROR_SIMILARITY_THRESHOLD: f32 = 0.85;

/// How many recent tool calls the semantic heuristics look back over.
const LOOP_WINDOW: usize = 20;

/// Longest error prefix kept in a signature. Tool errors can carry a whole
/// stack trace or a megabyte of stderr; the headline is what identifies the
/// failure, and comparing the tail is both slow and noisy.
const MAX_SIGNATURE_LEN: usize = 400;

/// Argument keys whose values are volatile plumbing (request ids, timestamps,
/// nonces). They differ on every call even when the call is *semantically* the
/// same, so byte-exact comparison misses the repeat. They are dropped before
/// comparison. Note `id` itself is **not** on this list: for many tools `id` is
/// the thing being fetched, and ignoring it would make legitimate iteration over
/// distinct ids look like a loop.
const VOLATILE_ARG_KEYS: &[&str] = &[
    "request_id",
    "requestid",
    "trace_id",
    "traceid",
    "correlation_id",
    "idempotency_key",
    "session_id",
    "sessionid",
    "nonce",
    "timestamp",
    "created_at",
    "updated_at",
    "_meta",
];

/// BR-30: configuration for the semantic (beyond byte-exact) loop heuristics.
///
/// Both heuristics warn before stopping persistent repetition. Completed calls
/// with changed results clear their window, so long tasks are judged by progress
/// rather than their total number of actions. Each stage can be disabled.
#[derive(Debug, Clone)]
pub struct SemanticLoopConfig {
    /// Master switch for both heuristics.
    pub enabled: bool,
    /// Normalized-argument similarity at or above which two calls to the same
    /// tool count as near-duplicates. `0.0..=1.0`.
    pub similarity_threshold: f32,
    /// Nth consecutive near-duplicate call that warns. `None` disables.
    pub near_dup_soft_warn: Option<u32>,
    /// Nth consecutive near-duplicate call that is denied. `None` disables.
    pub near_dup_hard_stop: Option<u32>,
    /// Nth call of an alternating `A/B/A/B` run that warns. `None` disables.
    pub oscillation_soft_warn: Option<u32>,
    /// Nth call of an alternating `A/B/A/B` run that is denied. `None` disables.
    pub oscillation_hard_stop: Option<u32>,
}

impl Default for SemanticLoopConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            similarity_threshold: DEFAULT_ARG_SIMILARITY_THRESHOLD,
            near_dup_soft_warn: Some(DEFAULT_NEAR_DUP_SOFT_WARN),
            near_dup_hard_stop: Some(DEFAULT_SEMANTIC_HARD_STOP),
            oscillation_soft_warn: Some(DEFAULT_OSCILLATION_SOFT_WARN),
            oscillation_hard_stop: Some(DEFAULT_SEMANTIC_HARD_STOP),
        }
    }
}

impl SemanticLoopConfig {
    /// Byte-exact detection only (the pre-BR-30 behavior).
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }
}

/// BR-31: configuration for the repeated-failing-result ("no progress") detector.
///
/// The three stages are expressed as "the Nth consecutive failure of this tool
/// with the same error":
///
/// * `soft_warn_at` — a hedged nudge is injected right after the failing result.
/// * `escalate_at` — the nudge becomes an explicit "you are not making progress;
///   change approach or ask the user".
/// * `hard_stop_at` — the *next* call to that tool is denied (the failure already
///   happened; only a future call can be blocked).
///
/// Unlike BR-30's heuristics, the hard stage is **on by default**: a run of
/// identical failures is evidence, not a guess — the tool ran, and it produced
/// the same error every time. The stop is also self-clearing: the denial is
/// itself an error with a different signature, so it breaks the streak and the
/// model gets to try again (and will be stopped again if it resumes the loop).
#[derive(Debug, Clone)]
pub struct FailureLoopConfig {
    /// Master switch.
    pub enabled: bool,
    /// Normalized-error-signature similarity at or above which two failures of
    /// the same tool count as "the same failure". `0.0..=1.0`.
    pub similarity_threshold: f32,
    /// Nth consecutive identical failure that earns a nudge. `None` disables.
    pub soft_warn_at: Option<u32>,
    /// Nth consecutive identical failure that escalates the nudge. `None` disables.
    pub escalate_at: Option<u32>,
    /// Nth consecutive identical failure after which the next call to the tool is
    /// denied. `None` disables the hard stage (nudge-only).
    pub hard_stop_at: Option<u32>,
    /// Stop persistent retryable failures after the same recovery warnings.
    /// A successful changed result clears the streak before a later retry;
    /// `false` keeps retryable failures advisory-only.
    pub deny_retryable: bool,
}

impl Default for FailureLoopConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            similarity_threshold: DEFAULT_ERROR_SIMILARITY_THRESHOLD,
            soft_warn_at: Some(DEFAULT_FAILURE_SOFT_WARN),
            escalate_at: Some(DEFAULT_FAILURE_ESCALATE_WARN),
            hard_stop_at: Some(DEFAULT_FAILURE_HARD_STOP),
            deny_retryable: true,
        }
    }
}

impl FailureLoopConfig {
    /// No result-aware detection at all (the pre-BR-31 behavior).
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }
}

/// BR-31: one completed tool call, reduced to what the no-progress detector
/// needs — which tool ran, and, if it failed, a normalized signature of its error.
///
/// BR-51 adds the failure's *class*: the detectors used to treat "the file does
/// not exist" and "the network blipped" as the same shapeless failure, and only
/// one of those is worth trying again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    pub tool_name: String,
    /// `None` when the call succeeded; `Some(signature)` when it failed.
    pub failure: Option<String>,
    /// BR-51: the taxonomy class of the failure, `None` on success (or when the
    /// taxonomy is disabled and the outcome was built without one).
    pub kind: Option<ToolErrorKind>,
    /// Authoritative operation retryability; absent keeps the legacy kind-based behavior.
    pub retryable_override: Option<bool>,
    /// The failure INSIDE this call when the call itself returned: a Code
    /// Execution script that handled an error from a tool it called.
    ///
    /// `failure` is then the inner tool's error, not this tool's. A run of them
    /// earns a warning that names the inner tool, and in the end stops that tool
    /// inside scripts ([`stopped_inner_tools`]). It never blocks this tool, which
    /// worked every time.
    pub handled: Option<HandledFailure>,
}

/// A failure that a Code Execution script handled: the tool it called, and what
/// the call's record says beside the error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandledFailure {
    /// The tool the script called.
    pub tool: String,
    /// Set when the call was refused, so the tool never ran.
    pub refused: Option<InnerRefusal>,
    /// The same tool answered another call of this script, so it works.
    pub tool_also_worked: bool,
    /// Tells two errors apart when the record does not carry their text.
    error_mark: Option<String>,
}

impl ToolOutcome {
    /// Could this exact call plausibly succeed if it were issued again? `false`
    /// for a success (there is nothing to retry) and for any unclassified failure
    /// — the conservative answer, matching the pre-BR-51 assumption.
    pub fn retryable(&self) -> bool {
        self.failure.is_some()
            && self
                .retryable_override
                .unwrap_or_else(|| self.kind.is_some_and(ToolErrorKind::retryable))
    }

    /// Did a script handle the refusal of a tool that [`stopped_inner_tools`]
    /// had stopped?
    fn was_stopped(&self) -> bool {
        self.handled
            .as_ref()
            .is_some_and(|inner| inner.refused == Some(InnerRefusal::Repeated))
    }
}

/// Did the Biorouter Browser or Biorouter Copilot refuse one field that only the person fills in
/// (BB-13, AD-12)? That is a rule's answer about one field, like a declined call, and it says
/// nothing about the next field: a form with six of them is not six failures of one kind, and
/// must not block the seventh field. The exact-repeat and near-duplicate guards still see the
/// call.
///
/// Known by the words the reply starts with, alone or behind the taxonomy's header. The tool
/// name is checked, so no other tool's text can claim it.
pub fn is_protected_field_refusal(outcome: &ToolOutcome) -> bool {
    use biorouter_mcp::protected_fields::REPLY;
    static BEGINNINGS: std::sync::LazyLock<[String; 2]> = std::sync::LazyLock::new(|| {
        let header = crate::agents::tool_errors::ToolError::new(
            ToolErrorKind::PermissionDenied,
            REPLY.to_string(),
        )
        .header();
        [
            error_signature(REPLY),
            error_signature(&format!("{header}\n{REPLY}")),
        ]
    });
    ["browser__", "computercontroller__"]
        .iter()
        .any(|server| outcome.tool_name.starts_with(server))
        && outcome.failure.as_deref().is_some_and(|signature| {
            BEGINNINGS
                .iter()
                .any(|beginning| signature.starts_with(beginning))
        })
}

/// Normalize an error message into a comparison signature: lowercased,
/// whitespace-collapsed, digit runs folded to `#`, truncated to the headline.
///
/// Folding digits is what makes two runs of the *same* failure compare equal
/// when the error embeds a pid, a timestamp, a byte offset, or a line number.
fn error_signature(text: &str) -> String {
    let collapsed = collapse_whitespace(text).to_lowercase();
    let mut signature = String::with_capacity(collapsed.len().min(MAX_SIGNATURE_LEN));
    let mut in_digits = false;
    for ch in collapsed.chars() {
        if signature.chars().count() >= MAX_SIGNATURE_LEN {
            break;
        }
        if ch.is_ascii_digit() {
            if !in_digits {
                signature.push('#');
                in_digits = true;
            }
        } else {
            in_digits = false;
            signature.push(ch);
        }
    }
    signature
}

/// A short mark that is equal for two errors with the same [`error_signature`].
/// It goes on the record of a script's call whose error text a person is not
/// shown, so that two different errors do not read as one repeated failure.
pub(crate) fn error_mark(text: &str) -> String {
    let digest: [u8; 32] = Sha256::digest(error_signature(text)).into();
    let mut head = [0; 8];
    head.copy_from_slice(&digest[..8]);
    format!("{:016x}", u64::from_be_bytes(head))
}

/// The error text of a failed tool result, or `None` when it succeeded. A tool
/// can fail two ways: a transport/protocol `Err`, or an `Ok` result flagged
/// `is_error` (the MCP "the tool ran and reported a failure" path) — both count.
fn failure_text(result: &ToolResult<CallToolResult>) -> Option<String> {
    match result {
        Err(error) => Some(error.message.to_string()),
        Ok(call) if call.is_error == Some(true) => {
            let text = call
                .content
                .iter()
                .filter_map(|content| content.as_text().map(|text| text.text.as_str()))
                .collect::<Vec<_>>()
                .join(" ");
            Some(if text.trim().is_empty() {
                "tool reported an error with no message".to_string()
            } else {
                text
            })
        }
        Ok(_) => None,
    }
}

/// Reduce a completed tool result to a [`ToolOutcome`].
///
/// The BR-51 classification is derived from the same result, so it is available
/// whether the taxonomy annotated the text or not (and, when it did, is read back
/// off the header rather than re-guessed).
pub fn tool_outcome(tool_name: &str, result: &ToolResult<CallToolResult>) -> ToolOutcome {
    if crate::agents::tool_errors::classify(result).is_none() {
        let reported = crate::agents::operation_outcome::observed_operations(tool_name, result)
            .into_iter()
            .find_map(|(_, operation)| operation.failure())
            .map(|error| ToolOutcome {
                tool_name: tool_name.to_string(),
                failure: Some(error_signature(&error.message)),
                kind: Some(error.kind),
                retryable_override: Some(error.retryable),
                handled: None,
            })
            .or_else(|| handled_failures(tool_name, result).into_iter().next());
        if let Some(outcome) = reported {
            return outcome;
        }
    }
    let failure = failure_text(result)
        .as_deref()
        .map(error_signature)
        .filter(|signature| !signature.is_empty());
    ToolOutcome {
        retryable_override: None,
        handled: None,
        tool_name: tool_name.to_string(),
        kind: failure
            .is_some()
            .then(|| crate::agents::tool_errors::classify(result).map(|error| error.kind))
            .flatten(),
        failure,
    }
}

/// One outcome for each tool whose error a script handled, empty for any other
/// call. A call Biorouter refused comes before one the tool failed: it is the
/// one the model must not try to write another way.
fn handled_failures(tool_name: &str, result: &ToolResult<CallToolResult>) -> Vec<ToolOutcome> {
    let mut failures = crate::agents::tool_errors::nested_tool_failures(tool_name, result);
    if failures.is_empty() {
        return Vec::new();
    }
    let refused =
        |refusal: Option<InnerRefusal>| refusal.is_some_and(InnerRefusal::is_biorouters_own);
    failures.sort_by_key(|failure| !refused(failure.refused));
    let worked = crate::agents::tool_errors::nested_tools_that_worked(tool_name, result);
    let mut seen = HashSet::new();
    failures
        .into_iter()
        .filter(|failure| seen.insert(failure.tool_name.clone()))
        .map(|failure| ToolOutcome {
            tool_name: tool_name.to_string(),
            failure: Some(error_signature(&format!(
                "{}: {}",
                failure.tool_name, failure.error.message
            ))),
            kind: Some(failure.error.kind),
            retryable_override: Some(failure.error.retryable),
            handled: Some(HandledFailure {
                tool_also_worked: worked.contains(&failure.tool_name),
                tool: failure.tool_name,
                refused: failure.refused,
                error_mark: failure.error_mark,
            }),
        })
        .collect()
}

/// The outcome of `request_id` as recorded in a tool-response message the agent
/// has just written (the BR-31 result-collection seam), or `None` when that
/// message carries no response for it.
pub fn outcome_from_response_message(
    tool_name: &str,
    request_id: &str,
    message: &Message,
) -> Option<ToolOutcome> {
    message
        .content
        .iter()
        .filter_map(|content| content.as_tool_response())
        .find(|response| response.id == request_id)
        .map(|response| tool_outcome(tool_name, &response.tool_result))
}

/// Every completed tool call since the last genuine user turn, in order, paired
/// with whether it failed. Requests and responses are matched by id, so a batch
/// of parallel calls is attributed correctly.
pub fn tool_outcomes_since_last_user_turn(messages: &[Message]) -> Vec<ToolOutcome> {
    let start = last_user_turn_index(messages);
    let mut names: HashMap<&str, String> = HashMap::new();
    let mut outcomes = Vec::new();

    for message in &messages[start..] {
        for content in &message.content {
            if let Some(request) = content.as_tool_request() {
                if let Ok(tool_call) = &request.tool_call {
                    names.insert(request.id.as_str(), tool_call.name.to_string());
                }
            } else if let Some(response) = content.as_tool_response() {
                let Some(tool_name) = names.get(response.id.as_str()) else {
                    continue;
                };
                outcomes.push(tool_outcome(tool_name, &response.tool_result));
            }
        }
    }

    if outcomes.len() > LOOP_WINDOW {
        outcomes.drain(..outcomes.len() - LOOP_WINDOW);
    }
    outcomes
}

/// A spawn refused by a full queue. Six pieces refused at once are no failing plan, and
/// must not block the tool: the queue empties.
pub(crate) fn is_full_queue(outcome: &ToolOutcome) -> bool {
    crate::agents::agent::is_spawn_tool_call(&outcome.tool_name)
        && outcome.kind == Some(ToolErrorKind::Transient)
}

/// The outcomes the failure run of `tool_name` is made of.
fn counts_for(outcome: &ToolOutcome, tool_name: &str) -> bool {
    outcome.tool_name == tool_name
        && !is_protected_field_refusal(outcome)
        && !is_full_queue(outcome)
}

/// Length of the trailing run of failures of `tool_name` whose error signatures
/// all match the most recent one. `0` when that tool's last call succeeded, or
/// when it has not run since the last user turn.
///
/// Only that tool's own outcomes are considered, so interleaved work with other
/// tools neither resets nor hides the streak. A *success* of the tool ends the
/// run (progress), and so does a failure with a materially different error — a
/// new error is new information, which is the opposite of being stuck.
///
/// A call that handled an error inside it ([`ToolOutcome::handled`]) and a call
/// that failed never count towards the same run: the first returned.
pub fn failing_streak(outcomes: &[ToolOutcome], tool_name: &str, threshold: f32) -> u32 {
    let mut own = outcomes
        .iter()
        .rev()
        .filter(|outcome| counts_for(outcome, tool_name));

    let Some(mut latest) = own.next().filter(|latest| latest.failure.is_some()) else {
        return 0;
    };

    let mut streak = 1u32;
    for outcome in own {
        if !same_failure(latest, outcome, threshold) {
            break;
        }
        streak += 1;
        if latest.was_stopped() {
            // The stop's own words say nothing of the failure behind it.
            latest = outcome;
        }
    }
    streak
}

/// Did two calls of one tool fail the same way?
fn same_failure(a: &ToolOutcome, b: &ToolOutcome, threshold: f32) -> bool {
    let (Some(a_text), Some(b_text)) = (a.failure.as_deref(), b.failure.as_deref()) else {
        return false;
    };
    match (&a.handled, &b.handled) {
        (None, None) => signatures_match(a_text, b_text, threshold),
        (Some(a_inner), Some(b_inner)) if a_inner.tool == b_inner.tool => {
            // Biorouter's refusals of one tool are one failure however they are
            // worded: a refusal quotes the path or command it refused.
            let refused_by_biorouter =
                |inner: &HandledFailure| inner.refused.is_some_and(InnerRefusal::is_biorouters_own);
            a.was_stopped()
                || b.was_stopped()
                || (refused_by_biorouter(a_inner) && refused_by_biorouter(b_inner))
                || (a_inner.refused == b_inner.refused
                    && a_inner.error_mark == b_inner.error_mark
                    && signatures_match(a_text, b_text, threshold))
        }
        _ => false,
    }
}

/// The failure inside `tool_name`'s most recent call, when that call itself
/// returned ([`ToolOutcome::handled`]).
fn latest_handled<'a>(outcomes: &'a [ToolOutcome], tool_name: &str) -> Option<&'a HandledFailure> {
    outcomes
        .iter()
        .rev()
        .find(|outcome| outcome.tool_name == tool_name)
        .and_then(|outcome| outcome.handled.as_ref())
}

fn signatures_match(a: &str, b: &str, threshold: f32) -> bool {
    a == b || string_similarity(a, b) >= threshold
}

/// BR-51: the taxonomy class of `tool_name`'s most recent failure, or `None` if
/// its last call succeeded, it has not run, or the failure was never classified.
pub fn latest_failure_kind(outcomes: &[ToolOutcome], tool_name: &str) -> Option<ToolErrorKind> {
    outcomes
        .iter()
        .rev()
        .find(|outcome| counts_for(outcome, tool_name))
        .filter(|outcome| outcome.failure.is_some())
        .and_then(|outcome| outcome.kind)
}

/// Is `tool_name`'s current failing run made of failures a retry could survive?
fn streak_is_retryable(outcomes: &[ToolOutcome], tool_name: &str) -> bool {
    outcomes
        .iter()
        .rev()
        .find(|outcome| counts_for(outcome, tool_name))
        .is_some_and(ToolOutcome::retryable)
}

/// BR-31: the nudge (if any) owed to `tool_name` after its latest result, given
/// every outcome since the last user turn (including the batch that just ran).
///
/// Returns `None` below the soft threshold, the hedged nudge between soft and
/// escalate, and the escalated nudge at or above it. The hard stop is *not*
/// expressed here — a failure that already happened cannot be un-run; it is
/// enforced on the next call by [`RepetitionInspector`].
pub fn failure_loop_nudge(
    config: &FailureLoopConfig,
    outcomes: &[ToolOutcome],
    tool_name: &str,
) -> Option<String> {
    if !config.enabled {
        return None;
    }
    let streak = failing_streak(outcomes, tool_name, config.similarity_threshold);
    let fired = |threshold: Option<u32>| threshold.is_some_and(|at| at > 0 && streak >= at);
    let kind = latest_failure_kind(outcomes, tool_name);
    let retryable = streak_is_retryable(outcomes, tool_name);

    if let Some(inner) = latest_handled(outcomes, tool_name) {
        // The model may never see a refusal its script caught, so a stop is
        // told at once rather than at the next threshold.
        let stopped = inner.refused == Some(InnerRefusal::Repeated);
        let will_stop = fired(config.escalate_at)
            && !inner.tool_also_worked
            && config.hard_stop_at.is_some_and(|at| at > 0)
            && (config.deny_retryable || !retryable);
        return (stopped || fired(config.soft_warn_at) || fired(config.escalate_at)).then(|| {
            handled_failure_nudge(
                tool_name,
                inner,
                streak,
                will_stop,
                &failure_diagnosis(kind, retryable),
            )
        });
    }

    if fired(config.escalate_at) {
        Some(escalated_failure_nudge(
            tool_name,
            streak,
            // A retryable streak is never hard-stopped unless the operator opted
            // in, so do not threaten the model with a block that will not come.
            config
                .hard_stop_at
                .filter(|_| config.deny_retryable || !retryable),
            kind,
            retryable,
        ))
    } else if fired(config.soft_warn_at) {
        Some(soft_failure_nudge(tool_name, streak, kind, retryable))
    } else {
        None
    }
}

/// BR-51: what the nudge can honestly say about the *class* of failure being
/// repeated. "Running it again will produce the same error again" is true of a
/// missing file and false of a flaky network — telling the model the wrong one
/// is worse than telling it nothing.
fn failure_diagnosis(kind: Option<ToolErrorKind>, retryable: bool) -> String {
    match kind {
        Some(kind) if retryable => format!(
            " The failures are classified '{}', i.e. retryable, so the tool itself may recover, \
             but blind repetition is not a plan: back off, change the request, or take a \
             different route.",
            kind.as_str()
        ),
        Some(kind) if kind.retryable() => format!(
            " The failures are classified '{}', but the operation reports that this failure is not retryable.",
            kind.as_str()
        ),
        Some(kind) => format!(
            " The failures are classified '{}', which is not retryable: {}",
            kind.as_str(),
            kind.guidance()
        ),
        None => String::new(),
    }
}

/// The warning for calls that each returned after handling the same error from
/// a tool inside them. It names that tool, because nothing is wrong with the
/// one that was called. A call that was refused never ran, so there is no error
/// of the tool's to diagnose and no other way of writing the call to suggest.
fn handled_failure_nudge(
    tool_name: &str,
    inner: &HandledFailure,
    streak: u32,
    will_stop: bool,
    diagnosis: &str,
) -> String {
    let inner_tool = &inner.tool;
    let stop_clause = if will_stop {
        format!(" If this goes on, scripts will not be able to call '{inner_tool}'.")
    } else {
        String::new()
    };
    match inner.refused {
        Some(InnerRefusal::Guard) => format!(
            "Biorouter refused '{inner_tool}' inside your last {streak} '{tool_name}' calls. The \
             refused calls did not run, and Biorouter will refuse them for as long as the reason \
             it gave holds. If the refusal names a permitted way, use that. Otherwise do not try \
             another spelling or another route: stop and tell the user what was refused and what \
             you need.{stop_clause}"
        ),
        Some(InnerRefusal::Approval) => format!(
            "'{inner_tool}' needed the user's approval inside your last {streak} '{tool_name}' \
             calls and did not get it, so those calls did not run. Do not ask for the same thing \
             in another form. Go on without it, or stop and tell the user what you need it \
             for.{stop_clause}"
        ),
        // The record of a stop does not say what led to it, so neither does this.
        Some(InnerRefusal::Repeated) => format!(
            "Biorouter did not run '{inner_tool}' inside your last '{tool_name}' call, because \
             script after script had got nowhere with it. The stop is automatic, and the user was \
             not asked about this call. Scripts cannot call '{inner_tool}' while nothing else \
             makes progress. Go on without it, or stop and tell the user exactly what is blocking \
             you."
        ),
        None => format!(
            "No progress on '{inner_tool}': your last {streak} '{tool_name}' calls returned, but \
             inside each of them '{inner_tool}' reported the same error. Handling that error \
             again will not clear it. Read what it says and fix its cause, call '{inner_tool}' \
             differently, or do without it.{stop_clause}{diagnosis}"
        ),
    }
}

fn soft_failure_nudge(
    tool_name: &str,
    streak: u32,
    kind: Option<ToolErrorKind>,
    retryable: bool,
) -> String {
    let repetition = if retryable {
        "Running it again may well produce the same error again."
    } else {
        "Running it again will produce the same error again."
    };
    let diagnosis = failure_diagnosis(kind, retryable);
    format!(
        "No progress: '{tool_name}' has now failed {streak} times in a row with the \
         same error. {repetition} Read what the \
         error actually says and fix its cause, or take a different route: a different \
         tool, a different input, or stopping to tell the user what is blocking you.{diagnosis}"
    )
}

fn escalated_failure_nudge(
    tool_name: &str,
    streak: u32,
    hard_stop_at: Option<u32>,
    kind: Option<ToolErrorKind>,
    retryable: bool,
) -> String {
    let stop_clause = match hard_stop_at {
        Some(at) if at > streak => format!(
            " Further calls to '{tool_name}' will be blocked automatically once it has \
             failed the same way {at} times."
        ),
        Some(_) => format!(
            " The next call to '{tool_name}' will be blocked automatically unless \
             something changes."
        ),
        None => String::new(),
    };
    let diagnosis = failure_diagnosis(kind, retryable);
    format!(
        "You are not making progress: '{tool_name}' has failed {streak} times in a row \
         with the same error, and the earlier warning changed nothing. Stop retrying it. \
         Do one of these instead: fix the underlying cause the error names, use a \
         different tool or approach, or stop and ask the user for what you are \
         missing.{stop_clause}{diagnosis}"
    )
}

/// The message the model sees in place of the tool result when the no-progress
/// guard denies a call. Like BR-29's, it states the real reason rather than
/// claiming the user declined.
fn failure_stop_reason(tool_name: &str, streak: u32) -> String {
    format!(
        "Biorouter did not run this tool call: '{tool_name}' has already failed \
         {streak} times in a row with the same error, and the warnings changed nothing. \
         The user did NOT decline it; this is an automatic no-progress guard. Repeating \
         a call that keeps failing the same way cannot make progress. Fix the cause the \
         error names, use a different tool or approach, or stop and tell the user exactly \
         what is blocking you. (If you call '{tool_name}' again and it keeps failing the \
         same way, it will be stopped again.)"
    )
}

/// What the PERSON is told when a repetition stop ends the turn.
///
/// A stop's `reason` is written for the agent ("The user did NOT decline it…
/// Change approach…") and stays the denied call's tool result, where the agent
/// reads it. It used to be the turn's ending too, and shown to the person it
/// read as a model failure addressed to somebody else (live QA, 2026-11-11: a
/// red "Model request failed" over the agent's own instructions). So the
/// ending is this plain sentence instead, naming the step the way a tool row
/// does (`decide`, not `decisions__decide`) and the run that tripped the
/// guard.
///
/// The desktop draws the same four sentences when an older daemon sends the
/// agent's text (`ui/desktop/src/utils/repetitionStop.ts`); keep them equal.
pub fn repetition_stop_notice(result: &InspectionResult, tool_name: &str) -> String {
    let step = tool_name.rsplit("__").next().unwrap_or(tool_name);
    let (what, unit) = match result.finding_id.as_deref() {
        Some(REPETITION_NEAR_DUP_HARD_FINDING_ID) => ("repeating nearly the same step", "times"),
        Some(REPETITION_OSCILLATION_HARD_FINDING_ID) => {
            ("going back and forth between the same two steps", "calls")
        }
        Some(FAILURE_LOOP_HARD_FINDING_ID) => {
            ("retrying a step that keeps failing the same way", "times")
        }
        _ => ("repeating the same step", "times"),
    };
    match stop_run_length(&result.reason, tool_name) {
        Some(run) => format!("Biorouter stopped the agent {what} ({step}, {run} {unit})."),
        None => format!("Biorouter stopped the agent {what} ({step})."),
    }
}

/// The run length a hard-stop reason states: "… 5 times …" in the exact,
/// near-duplicate and failure stops, "your last 6 tool calls …" in the
/// oscillation stop. Read out of the reason because every formatter above
/// writes it there and nowhere else; the quoted tool name is removed first so a
/// name with digits in it cannot be read as the count. Pinned against all four
/// formatters in `the_person_hears_a_plain_sentence_for_every_hard_stop`.
fn stop_run_length(reason: &str, tool_name: &str) -> Option<u32> {
    static RUN: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\b(\d+) (?:times|tool calls)\b").expect("valid run-length pattern")
    });
    let reason = reason.replace(&format!("'{tool_name}'"), "''");
    RUN.captures(&reason)?.get(1)?.as_str().parse().ok()
}

// Helper struct for internal tracking
#[derive(Debug, Clone)]
struct InternalToolCall {
    name: String,
    parameters: Value,
    /// `parameters` with volatile keys dropped and strings whitespace-collapsed.
    /// Two calls that differ only in plumbing compare equal here.
    normalized: Value,
}

impl InternalToolCall {
    /// Exact match: same tool and JSON-equivalent arguments (BR-29).
    fn matches(&self, other: &InternalToolCall) -> bool {
        self.name == other.name && self.parameters == other.parameters
    }

    /// Same tool and same *normalized* arguments — identical modulo volatile
    /// plumbing and whitespace. Used as the oscillation signature.
    fn same_shape(&self, other: &InternalToolCall) -> bool {
        self.name == other.name && self.normalized == other.normalized
    }

    /// Same tool, and normalized arguments at least `threshold` similar: the
    /// "same call with an argument tweak" relation.
    fn near_matches(&self, other: &InternalToolCall, threshold: f32) -> bool {
        self.name == other.name && arg_similarity(&self.normalized, &other.normalized) >= threshold
    }

    /// A stable key for "this exact call". Two calls with the same name and the
    /// same arguments have the same signature within a user turn.
    fn signature(&self) -> String {
        format!("{}\n{}", self.name, self.parameters)
    }

    fn from_tool_call(tool_call: &CallToolRequestParams) -> Self {
        let name = tool_call.name.to_string();
        let raw_parameters = tool_call
            .arguments
            .as_ref()
            .map(|obj| Value::Object(obj.clone()))
            .unwrap_or(Value::Null);
        let parameters = canonicalize_json(&raw_parameters);
        let normalized = normalize_args(&parameters);
        Self {
            name,
            parameters,
            normalized,
        }
    }

    fn from_request(tool_request: &ToolRequest) -> Option<Self> {
        tool_request
            .tool_call
            .as_ref()
            .ok()
            .map(Self::from_tool_call)
    }
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));

            let mut sorted = Map::new();
            for (key, value) in entries {
                sorted.insert(key.clone(), canonicalize_json(value));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

/// Drop volatile keys and collapse whitespace inside strings, recursively.
fn normalize_args(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, val) in map {
                if is_volatile_key(key) {
                    continue;
                }
                out.insert(key.clone(), normalize_args(val));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(normalize_args).collect()),
        Value::String(text) => Value::String(collapse_whitespace(text)),
        other => other.clone(),
    }
}

fn is_volatile_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    VOLATILE_ARG_KEYS.contains(&lowered.as_str())
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Flatten a normalized argument value into `path -> leaf` pairs.
fn flatten_leaves(value: &Value, path: &str, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.insert(path.to_string(), Value::Object(Map::new()));
                return;
            }
            for (key, val) in map {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                flatten_leaves(val, &child, out);
            }
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.insert(path.to_string(), Value::Array(Vec::new()));
                return;
            }
            for (index, item) in items.iter().enumerate() {
                flatten_leaves(item, &format!("{path}[{index}]"), out);
            }
        }
        leaf => {
            out.insert(path.to_string(), leaf.clone());
        }
    }
}

/// Similarity of two *normalized* argument sets, in `0.0..=1.0`.
///
/// Leaves are compared per path: equal leaves score 1, two strings score their
/// character-trigram Jaccard scaled by their length ratio, anything else scores
/// 0. A path present on only one side scores 0. The result is the LOWEST leaf
/// score, so the calls are as similar as their least similar argument: a
/// one-token tweak inside a long command stays high, while a single changed
/// filename, page offset or model name (one replaced argument) drops it to that
/// argument's score — well below any usable threshold — however many other
/// arguments are identical. That asymmetry is the point: it flags "same call,
/// nudged" and ignores "different input, same shape".
///
/// G-1: this used to be the mean over the union of paths, so one differing
/// short argument among many identical ones (a `decide` vote asking the same
/// 20 chunks of five models, one call per `model`) stayed above the threshold
/// and was warned about as a loop. Calls whose arguments differ are not repeats.
fn arg_similarity(a: &Value, b: &Value) -> f32 {
    if a == b {
        return 1.0;
    }
    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    flatten_leaves(a, "", &mut left);
    flatten_leaves(b, "", &mut right);

    let paths: HashSet<&String> = left.keys().chain(right.keys()).collect();
    if paths.is_empty() {
        return 1.0;
    }

    paths
        .iter()
        .map(|path| match (left.get(*path), right.get(*path)) {
            (Some(lhs), Some(rhs)) => leaf_similarity(lhs, rhs),
            _ => 0.0,
        })
        .fold(1.0_f32, f32::min)
}

fn leaf_similarity(a: &Value, b: &Value) -> f32 {
    if a == b {
        return 1.0;
    }
    match (a, b) {
        (Value::String(lhs), Value::String(rhs)) => string_similarity(lhs, rhs),
        _ => 0.0,
    }
}

/// Character-trigram Jaccard similarity, scaled by the length ratio so that a
/// much longer string never scores high against a short prefix of itself.
fn string_similarity(a: &str, b: &str) -> f32 {
    let left: Vec<char> = a.chars().collect();
    let right: Vec<char> = b.chars().collect();
    if left.len() < 3 || right.len() < 3 {
        // Too short for trigrams; only exact equality (handled above) counts.
        return 0.0;
    }

    let left_grams = trigrams(&left);
    let right_grams = trigrams(&right);
    let intersection = left_grams.intersection(&right_grams).count() as f32;
    let union = left_grams.union(&right_grams).count() as f32;
    if union == 0.0 {
        return 0.0;
    }

    let length_ratio = left.len().min(right.len()) as f32 / left.len().max(right.len()) as f32;
    (intersection / union) * length_ratio
}

fn trigrams(chars: &[char]) -> HashSet<String> {
    chars
        .windows(3)
        .map(|window| window.iter().collect::<String>())
        .collect()
}

/// Length of the trailing run of calls that are all near-duplicates of the most
/// recent call, plus whether that run is byte-exact throughout.
///
/// Every member is compared against the *last* call rather than against its
/// predecessor: chained pairwise comparison would let a slowly drifting sequence
/// (each call 0.9 similar to the one before, but nothing like the first)
/// accumulate an arbitrarily long "streak".
fn trailing_near_dup_run(seq: &[InternalToolCall], threshold: f32) -> (u32, bool) {
    let Some(current) = seq.last() else {
        return (0, true);
    };
    let mut run = 1u32;
    let mut all_exact = true;
    for previous in seq.iter().rev().skip(1) {
        if !previous.near_matches(current, threshold) {
            break;
        }
        if !previous.matches(current) {
            all_exact = false;
        }
        run += 1;
    }
    (run, all_exact)
}

/// Length of the trailing `A/B/A/B` alternation ending at the last call, where
/// `A != B` and each of `A`, `B` recurs with the same normalized shape. Returns
/// 0 when the tail is not an alternation.
fn trailing_oscillation_run(seq: &[InternalToolCall]) -> u32 {
    let len = seq.len();
    if len < 4 {
        return 0;
    }
    let (current, previous) = (&seq[len - 1], &seq[len - 2]);
    if current.same_shape(previous) {
        // A/A is plain repetition, not oscillation — BR-29 owns that.
        return 0;
    }

    let mut run = 2u32;
    let mut index = len - 3;
    loop {
        let expected = if (len - 1 - index).is_multiple_of(2) {
            current
        } else {
            previous
        };
        if !seq[index].same_shape(expected) {
            break;
        }
        run += 1;
        if index == 0 {
            break;
        }
        index -= 1;
    }

    if run >= 4 {
        run
    } else {
        0
    }
}

/// Index of the first message after the last genuine user turn. Loop-guard
/// nudges and other agent-authored injections are `Message::user()` with
/// `user_visible == false`, and tool *responses* are also user-role messages, so
/// neither resets the window.
fn last_user_turn_index(messages: &[Message]) -> usize {
    messages
        .iter()
        .rposition(|message| {
            message.role == Role::User
                && message.metadata.user_visible
                && !message
                    .content
                    .iter()
                    .any(|content| content.as_tool_response().is_some())
        })
        .map(|index| index + 1)
        .unwrap_or(0)
}

#[derive(Debug)]
struct CallObservation {
    id: String,
    call: InternalToolCall,
    outcome: Option<ToolOutcome>,
    fingerprint: Option<[u8; 32]>,
    active_job: bool,
    response_index: Option<usize>,
    /// The tools a script called whose errors it handled, and the ones that
    /// answered it. Both empty for any other call.
    handled: Vec<ToolOutcome>,
    worked_inside: HashSet<String>,
}

struct RepetitionHistory {
    calls: Vec<InternalToolCall>,
    completed: Vec<InternalToolCall>,
    near_dup_completed: Vec<InternalToolCall>,
    outcomes: Vec<ToolOutcome>,
    limit: usize,
}

fn call_observations(messages: &[Message], limit: usize) -> Vec<CallObservation> {
    let start = last_user_turn_index(messages);
    let mut calls = Vec::with_capacity(limit.min(LOOP_WINDOW));
    let mut first_request_index = messages.len();
    'messages: for (index, message) in messages.iter().enumerate().skip(start).rev() {
        for request in message
            .content
            .iter()
            .rev()
            .filter_map(|part| part.as_tool_request())
        {
            if let Some(call) = InternalToolCall::from_request(request) {
                first_request_index = index;
                calls.push(CallObservation {
                    id: request.id.clone(),
                    call,
                    outcome: None,
                    fingerprint: None,
                    active_job: false,
                    response_index: None,
                    handled: Vec::new(),
                    worked_inside: HashSet::new(),
                });
                if calls.len() == limit {
                    break 'messages;
                }
            }
        }
    }
    calls.reverse();
    let indices: HashMap<_, _> = calls
        .iter()
        .enumerate()
        .map(|(i, call)| (call.id.clone(), i))
        .collect();
    for (index, message) in messages.iter().enumerate().skip(first_request_index) {
        for response in message
            .content
            .iter()
            .filter_map(|part| part.as_tool_response())
        {
            let Some(&call_index) = indices.get(&response.id) else {
                continue;
            };
            let observation = &mut calls[call_index];
            observation.outcome = Some(tool_outcome(&observation.call.name, &response.tool_result));
            observation.response_index = Some(index);
            observation.handled = handled_failures(&observation.call.name, &response.tool_result);
            observation.worked_inside = crate::agents::tool_errors::nested_tools_that_worked(
                &observation.call.name,
                &response.tool_result,
            );
            if let Ok(result) = &response.tool_result {
                observation.active_job = active_operation_result(&observation.call, result);
                if result.is_error != Some(true)
                    && observation
                        .outcome
                        .as_ref()
                        .is_some_and(|outcome| outcome.failure.is_none())
                {
                    observation.active_job |= active_job_result(&observation.call, result);
                    observation.fingerprint =
                        Some(call_result_fingerprint(&observation.call.name, result));
                }
            }
        }
    }
    calls
}

/// What the repetition guard adds for the agent when the repeated call is
/// `decide`: that the answer will not change, and the two ways to get a
/// second look at the unsure items instead. Empty for every other tool.
fn decide_repeat_note(tool_name: &str) -> &'static str {
    if !is_decide_tool(tool_name) {
        return "";
    }
    " A decision model gives the same answer to the same text, so the same decide gets the \
     result you already have: use it. That result lists the low-confidence ids. For a second \
     opinion on those, call decide once with `escalate` {\"model\": \"<another decision \
     model>\", \"below\": 0.8}, or with `only_ids` set to those ids and another `model`."
}

/// Keys of a `decide` result that change on every call whatever was decided:
/// the batch id the decision history files it under, and how long it took.
const DECIDE_VOLATILE_RESULT_KEYS: &[&str] = &["batchId", "elapsedMs"];

/// Whether `tool_name` is the `decide` tool, whose answer to the same
/// questions over the same chunks is the same answer: a decision model reads
/// the same text the same way.
fn is_decide_tool(tool_name: &str) -> bool {
    tool_name == crate::agents::decisions_extension::DECIDE_TOOL_NAME
}

/// What a completed call's result is compared by, to tell a changed result
/// from the same one. A `decide` result names a fresh batch id and its
/// elapsed time on every call, so it is compared by what it decided (its
/// structured summary without those two keys): an identical decide over
/// identical chunks then reads as the unchanged result it is, rather than as
/// progress (live QA, 2026-11-11: an agent re-ran the same 30-note decide 24
/// times, and every run cleared the guard's window).
fn call_result_fingerprint(tool_name: &str, result: &CallToolResult) -> [u8; 32] {
    if is_decide_tool(tool_name) {
        if let Some(Value::Object(summary)) = &result.structured_content {
            let decided: Map<String, Value> = summary
                .iter()
                .filter(|(key, _)| !DECIDE_VOLATILE_RESULT_KEYS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let bytes =
                serde_json::to_vec(&canonicalize_json(&Value::Object(decided))).unwrap_or_default();
            return Sha256::digest(bytes).into();
        }
    }
    result_fingerprint(result)
}

fn result_fingerprint(result: &CallToolResult) -> [u8; 32] {
    let mut value = serde_json::json!({
        "content": result.content,
        "structured_content": result.structured_content,
    });
    if let Some(content) = value.get_mut("content").and_then(Value::as_array_mut) {
        for part in content {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                    part["text"] = parsed;
                }
            }
        }
    }
    let bytes = serde_json::to_vec(&normalize_args(&value)).unwrap_or_default();
    Sha256::digest(bytes).into()
}

fn active_job_state(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    let has_id = [
        "job_id",
        "jobId",
        "operation_id",
        "operationId",
        "task_id",
        "taskId",
        "session_id",
        "sessionId",
        "run_id",
        "runId",
        "check_run_id",
    ]
    .iter()
    .any(|key| {
        object
            .get(*key)
            .is_some_and(|id| id.as_str().is_some_and(|id| !id.is_empty()) || id.is_u64())
    });
    // `phase` and the wider active vocabulary (`executing`, `streaming`, …) are
    // what connectors such as cdwagent report; see `job_status`.
    has_id
        && ["status", "state", "phase"].iter().any(|key| {
            object
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|state| {
                    job_status::state_word_activity(state) == job_status::JobActivity::Active
                })
        })
}

fn active_operation_result(call: &InternalToolCall, result: &CallToolResult) -> bool {
    use crate::agents::operation_outcome::{OperationOutcome, OperationStatus};

    if result.is_error == Some(true) || jobs::is_start(result) {
        return false;
    }
    let active = |operation: OperationOutcome| {
        matches!(
            operation.status,
            OperationStatus::Queued | OperationStatus::Running
        )
    };
    OperationOutcome::from_call(result).is_some_and(active)
        || (crate::agents::code_execution_extension::is_execute_code_call(&call.name)
            && result
                .meta
                .as_ref()
                .and_then(|meta| meta.get("biorouter/tool-calls"))
                .and_then(Value::as_array)
                .is_some_and(|records| {
                    records
                        .iter()
                        .filter(|record| record.get("status").and_then(Value::as_str) == Some("ok"))
                        .filter_map(|record| record.get("operation"))
                        .filter_map(OperationOutcome::from_value)
                        .any(active)
                }))
}

fn active_job_result(call: &InternalToolCall, result: &CallToolResult) -> bool {
    if result.is_error == Some(true) || jobs::is_start(result) {
        return false;
    }
    if active_operation_result(call, result) {
        return true;
    }
    if result
        .structured_content
        .as_ref()
        .is_some_and(active_job_state)
        || result
            .content
            .iter()
            .filter_map(|part| part.as_text())
            .any(|text| {
                serde_json::from_str::<Value>(&text.text)
                    .ok()
                    .as_ref()
                    .is_some_and(active_job_state)
            })
    {
        return true;
    }
    // The built-in shell predates structured job results. Match its actual
    // job-bound status header, never arbitrary tool prose containing "running".
    if call.name.rsplit("__").next() != Some("shell_status") {
        return false;
    }
    let Some(id) = call.parameters.get("job_id").and_then(Value::as_str) else {
        return false;
    };
    result
        .content
        .iter()
        .filter_map(|part| part.as_text())
        .any(|text| {
            text.text.lines().next().is_some_and(|line| {
                line.starts_with(&format!("job {id} [")) && line.contains("], status: running (")
            })
        })
}

fn observation_progress(
    calls: &[CallObservation],
    index: usize,
    fresh_input: bool,
    threshold: f32,
) -> bool {
    let current = &calls[index];
    if current.active_job {
        return true;
    }
    let Some(fingerprint) = current.fingerprint else {
        return false;
    };
    if let Some(previous) = calls[..index]
        .iter()
        .rev()
        .find(|previous| previous.call.same_shape(&current.call) && previous.outcome.is_some())
    {
        return previous.fingerprint != Some(fingerprint);
    }
    if fresh_input {
        return true;
    }
    let previous = calls[..index].iter().rev().find(|previous| {
        previous.call.near_matches(&current.call, threshold) && previous.outcome.is_some()
    });
    match previous {
        Some(previous) => previous.fingerprint != Some(fingerprint),
        None => fresh_input,
    }
}

fn last_progress_index(
    calls: &[CallObservation],
    fresh_input: bool,
    threshold: f32,
) -> Option<usize> {
    (0..calls.len())
        .rev()
        .find(|index| observation_progress(calls, *index, fresh_input, threshold))
}

/// Whether a newly completed tool call produced a changed successful result,
/// succeeded on a new input, or confirmed that an identified job is still active.
/// Only a bounded recent window is retained while comparing results.
pub fn tool_progress_since(messages: &[Message], start_index: usize) -> bool {
    let calls = call_observations(messages, LOOP_WINDOW);
    (0..calls.len()).any(|index| {
        calls[index]
            .response_index
            .is_some_and(|response| response >= start_index)
            && observation_progress(&calls, index, true, DEFAULT_ARG_SIMILARITY_THRESHOLD)
    })
}

/// Check newly completed response identities even when compaction renumbered
/// the conversation while the tool batch was running.
pub fn tool_progress_for_responses(messages: &[Message], response_ids: &HashSet<String>) -> bool {
    let calls = call_observations(messages, LOOP_WINDOW);
    (0..calls.len()).any(|index| {
        response_ids.contains(&calls[index].id)
            && calls[index].response_index.is_some()
            && observation_progress(&calls, index, true, DEFAULT_ARG_SIMILARITY_THRESHOLD)
    })
}

/// Failure evidence after the most recent successful change of approach.
/// Re-reading an unchanged result does not repeatedly clear a failing streak.
pub fn tool_outcomes_since_last_progress(
    messages: &[Message],
    config: &FailureLoopConfig,
) -> Vec<ToolOutcome> {
    calls_since_last_progress(messages, config)
        .into_iter()
        .filter_map(|call| call.outcome)
        .collect()
}

fn calls_since_last_progress(
    messages: &[Message],
    config: &FailureLoopConfig,
) -> Vec<CallObservation> {
    let limit = [config.soft_warn_at, config.escalate_at, config.hard_stop_at]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0)
        .max(LOOP_WINDOW as u32) as usize;
    let mut calls = call_observations(messages, limit);
    let start = last_progress_index(&calls, true, DEFAULT_ARG_SIMILARITY_THRESHOLD).unwrap_or(0);
    calls.drain(..start);
    calls
}

/// What scripts kept meeting before a tool inside them was stopped. The model
/// is told this, and each asks something different of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCause {
    /// One of Biorouter's rules refused the calls, and nobody was asked.
    Refused,
    /// The calls needed a person's approval and did not get it.
    NotApproved,
    /// The tool ran and failed.
    Failed,
    /// Only the stop itself is on record, so what led to it is not known.
    Unknown,
}

impl StopCause {
    /// The cause of a run of [`inner_failing_run`], from the latest script that
    /// met something other than the stop.
    fn of(run: &[&ToolOutcome]) -> Self {
        let behind = run
            .iter()
            .filter(|outcome| !outcome.was_stopped())
            .find_map(|outcome| outcome.handled.as_ref());
        match behind.map(|inner| inner.refused) {
            Some(None) => Self::Failed,
            Some(Some(InnerRefusal::Guard)) => Self::Refused,
            Some(Some(InnerRefusal::Approval)) => Self::NotApproved,
            Some(Some(InnerRefusal::Repeated)) | None => Self::Unknown,
        }
    }
}

/// A tool that scripts may not call for now. See [`stopped_inner_tools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedInnerTool {
    pub tool: String,
    /// Scripts in a row that met the failure, the ones stopped for it included.
    pub streak: u32,
    pub cause: StopCause,
}

impl StoppedInnerTool {
    /// What the script is told in place of the tool's answer.
    pub fn reason(&self) -> String {
        let Self { tool, streak, .. } = self;
        let not_declined = "The user did NOT decline it; this is an automatic no-progress guard.";
        let blocked = "stop and tell the user exactly what is blocking you.";
        let (happened, stopped_by, otherwise) = match self.cause {
            StopCause::Refused => (
                format!("Biorouter has refused it in {streak} scripts in a row"),
                not_declined,
                blocked,
            ),
            StopCause::Failed => (
                format!("it has failed the same way in {streak} scripts in a row"),
                not_declined,
                blocked,
            ),
            // The user may have said no, so nothing here says that they did not.
            StopCause::NotApproved => (
                format!(
                    "it needed the user's approval in {streak} scripts in a row and did not get it"
                ),
                "This stop is automatic, and the user was not asked about this call. Do not ask \
                 for the same thing in another form.",
                "stop and tell the user what you need it for.",
            ),
            StopCause::Unknown => (
                format!("it has got nowhere in {streak} scripts in a row"),
                "This stop is automatic, and the user was not asked about this call.",
                blocked,
            ),
        };
        format!(
            "Biorouter did not run '{tool}': {happened}, and the warnings changed nothing. \
             {stopped_by} Scripts cannot call '{tool}' while nothing else makes progress. Go on \
             without it, or {otherwise}"
        )
    }

    /// The same for the person, on the call's own row.
    pub fn user_note(&self) -> &'static str {
        match self.cause {
            StopCause::Refused => "Not run: Biorouter refused it too many times in a row",
            StopCause::NotApproved => "Not run: it went without approval too many times in a row",
            StopCause::Failed => "Not run: it failed the same way too many times in a row",
            StopCause::Unknown => "Not run: it got nowhere too many times in a row",
        }
    }
}

/// The tools a Code Execution script may not call now, because the scripts
/// before it handled the same failure of theirs `hard_stop_at` times in a row.
///
/// The hard stop of a failure that scripts handle. Each of those scripts worked,
/// so the stop is on the tool inside them and never on the script tool, which is
/// also the way to every other tool. It holds for as long as the failures before
/// it count: scripts that run into the stop keep it, and new progress or a new
/// user turn ends it, as for every count of this guard.
///
/// Every handled failure of a script counts, not only the one its
/// [`ToolOutcome`] reports. A script in which the tool also answered a call ends
/// the run, because a tool that works is not stopped for one call that does not.
pub fn stopped_inner_tools(
    messages: &[Message],
    config: &FailureLoopConfig,
) -> Vec<StoppedInnerTool> {
    let Some(hard_stop_at) = config.hard_stop_at.filter(|at| config.enabled && *at > 0) else {
        return Vec::new();
    };
    let calls = calls_since_last_progress(messages, config);
    let mut seen = HashSet::new();
    calls
        .iter()
        .flat_map(|call| &call.handled)
        .filter_map(|outcome| outcome.handled.as_ref())
        .filter(|inner| seen.insert(inner.tool.as_str()))
        .filter_map(|inner| {
            let run = inner_failing_run(&calls, &inner.tool, config.similarity_threshold);
            let failure = run.iter().find(|outcome| !outcome.was_stopped());
            let already_stopped = run.iter().any(|outcome| outcome.was_stopped());
            let streak = run.len() as u32;
            if !already_stopped && streak < hard_stop_at {
                return None;
            }
            if !config.deny_retryable && failure.is_some_and(|outcome| outcome.retryable()) {
                return None;
            }
            Some(StoppedInnerTool {
                tool: inner.tool.clone(),
                streak,
                cause: StopCause::of(&run),
            })
        })
        .collect()
}

/// The trailing run of scripts that handled the same failure of `tool`, latest
/// first. Calls that did not reach the tool neither end the run nor count.
fn inner_failing_run<'a>(
    calls: &'a [CallObservation],
    tool: &str,
    threshold: f32,
) -> Vec<&'a ToolOutcome> {
    let mut run: Vec<&ToolOutcome> = Vec::new();
    let mut latest: Option<&ToolOutcome> = None;
    for call in calls.iter().rev() {
        if call.worked_inside.contains(tool) {
            break;
        }
        let Some(outcome) = call.handled.iter().find(|outcome| {
            outcome
                .handled
                .as_ref()
                .is_some_and(|inner| inner.tool == tool)
        }) else {
            continue;
        };
        if latest.is_some_and(|latest| !same_failure(latest, outcome, threshold)) {
            break;
        }
        if latest.is_none_or(ToolOutcome::was_stopped) {
            latest = Some(outcome);
        }
        run.push(outcome);
    }
    run
}

/// Staged repetition guard (BR-29).
///
/// Exact tool-call signatures are counted while completed results remain
/// unchanged, including duplicates in the current batch. Successful changed
/// results, active jobs and a new user turn clear the no-progress window.
///
/// * `soft_warn_at` — the call still runs, but a non-blocking warning is emitted
///   (`InspectionAction::Warn`) and injected into the model's context so it can
///   change approach before it is stopped.
/// * `hard_stop_at` — the call is denied (`InspectionAction::Deny`).
///
/// A single hard deny with no prior nudge was the old behavior; the soft stage
/// gives the model one chance to break the loop itself.
/// BR-30 adds two heuristics on top, over the calls made since the last user
/// turn: *near-duplicate* repeats (same tool, arguments only tweaked) and
/// *`A/B/A/B` oscillation*. Both warn before blocking persistent repetition.
///
/// BR-31 adds the result-aware stage: a tool that keeps *failing the same way*
/// is denied here, on its next call. The nudges that precede that stop are
/// emitted at the result-collection seam in the agent loop (a failure cannot be
/// pre-empted — only the call after it can).
#[derive(Debug)]
pub struct RepetitionInspector {
    /// Nth identical call in one user turn that earns a non-blocking warning.
    /// `None` (or `>= hard_stop_at`) disables the soft stage.
    soft_warn_at: Option<u32>,
    /// Nth identical call in one user turn that is denied. `None` disables the guard.
    hard_stop_at: Option<u32>,
    /// BR-30 near-duplicate + oscillation heuristics.
    semantic: SemanticLoopConfig,
    /// BR-31 repeated-failing-result guard (hard stage only; see above).
    failure: FailureLoopConfig,
}

impl RepetitionInspector {
    /// Hard-stop-only guard: deny once a call has repeated *more than*
    /// `max_repetitions` times in one user turn. No soft stage or semantic heuristics.
    pub fn new(max_repetitions: Option<u32>) -> Self {
        Self {
            soft_warn_at: None,
            hard_stop_at: max_repetitions.map(|max| max.saturating_add(1)),
            semantic: SemanticLoopConfig::disabled(),
            failure: FailureLoopConfig::disabled(),
        }
    }

    /// Staged guard: warn on the `soft_warn_at`-th identical call, deny on the
    /// `hard_stop_at`-th. If `soft_warn_at >= hard_stop_at` the soft stage never
    /// fires and this degrades to a hard stop. The BR-30 semantic heuristics run
    /// with their default staged configuration; override with
    /// [`RepetitionInspector::with_semantic`].
    pub fn staged(soft_warn_at: u32, hard_stop_at: u32) -> Self {
        Self {
            soft_warn_at: (soft_warn_at > 0).then_some(soft_warn_at),
            hard_stop_at: (hard_stop_at > 0).then_some(hard_stop_at),
            semantic: SemanticLoopConfig::default(),
            failure: FailureLoopConfig::default(),
        }
    }

    /// Replace the BR-30 semantic-loop configuration.
    pub fn with_semantic(mut self, semantic: SemanticLoopConfig) -> Self {
        self.semantic = semantic;
        self
    }

    /// Replace the BR-31 repeated-failing-result configuration.
    pub fn with_failure_loop(mut self, failure: FailureLoopConfig) -> Self {
        self.failure = failure;
        self
    }

    fn history(&self, messages: &[Message]) -> RepetitionHistory {
        let history_limit = [
            self.soft_warn_at,
            self.hard_stop_at,
            self.semantic.near_dup_soft_warn,
            self.semantic.near_dup_hard_stop,
            self.semantic.oscillation_soft_warn,
            self.semantic.oscillation_hard_stop,
            self.failure.soft_warn_at,
            self.failure.escalate_at,
            self.failure.hard_stop_at,
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0)
        .max(LOOP_WINDOW as u32) as usize;
        let observations = call_observations(messages, history_limit);
        let progress =
            last_progress_index(&observations, false, self.semantic.similarity_threshold);
        let start = progress
            .map(|index| index + usize::from(observations[index].active_job))
            .unwrap_or(0);
        let turn_calls: Vec<_> = observations
            .iter()
            .skip(start)
            .map(|item| item.call.clone())
            .collect();
        let fresh_progress_start =
            last_progress_index(&observations, true, self.semantic.similarity_threshold)
                .unwrap_or(0);
        let outcomes = if self.failure.enabled {
            observations
                .iter()
                .skip(fresh_progress_start)
                .filter_map(|call| call.outcome.clone())
                .collect()
        } else {
            Vec::new()
        };
        let completed = observations
            .iter()
            .skip(start)
            .filter(|item| item.outcome.is_some())
            .map(|item| item.call.clone())
            .collect();
        // Similar successful inputs can be distinct work with identical output.
        // Keep cycle evidence, but require new no-progress evidence for a near-duplicate stop.
        let near_dup_completed = observations
            .iter()
            .skip(start.max(fresh_progress_start))
            .filter(|item| item.outcome.is_some())
            .map(|item| item.call.clone())
            .collect();
        RepetitionHistory {
            calls: turn_calls,
            completed,
            near_dup_completed,
            outcomes,
            limit: history_limit,
        }
    }

    /// The message the model sees in place of the tool result when a call is
    /// hard-stopped. It states the *real* reason — the repetition guard fired —
    /// rather than claiming the user declined (which was the old, misleading
    /// `DECLINED_RESPONSE`).
    fn hard_stop_reason(tool_name: &str, repeat_count: u32) -> String {
        format!(
            "Biorouter stopped this tool call: '{tool_name}' has now been called \
             with identical arguments {repeat_count} times without a changed result. The user did \
             NOT decline it; this is an automatic repetition guard. Repeating the \
             same call will not produce a different result.{} Change approach: vary \
             the arguments, use a different tool, or explain what is blocking you \
             and stop.",
            decide_repeat_note(tool_name)
        )
    }

    /// Non-blocking nudge injected into the model's context. The call still ran.
    fn soft_warn_reason(tool_name: &str, repeat_count: u32, hard_stop_at: Option<u32>) -> String {
        let stop = hard_stop_at
            .map(|limit| {
                format!(" It will be stopped automatically on the {limit}th unchanged call.")
            })
            .unwrap_or_default();
        format!(
            "Repetition warning: you have called '{tool_name}' with identical \
             arguments {repeat_count} times without a changed result.{stop}{} \
             Change approach now: vary the arguments, use a different tool, or \
             explain what is blocking you and stop.",
            decide_repeat_note(tool_name)
        )
    }

    fn inspect_exact(
        &self,
        request_id: &str,
        tool_name: &str,
        repeat_count: u32,
    ) -> Option<(InspectionResult, u32)> {
        let (action, reason, finding_id) = if self.hard_stop_at.is_some_and(|at| repeat_count >= at)
        {
            (
                InspectionAction::Deny,
                Self::hard_stop_reason(tool_name, repeat_count),
                REPETITION_HARD_FINDING_ID,
            )
        } else if self.soft_warn_at.is_some_and(|at| repeat_count >= at) {
            (
                InspectionAction::Warn,
                Self::soft_warn_reason(tool_name, repeat_count, self.hard_stop_at),
                REPETITION_SOFT_FINDING_ID,
            )
        } else {
            return None;
        };
        Some((
            InspectionResult {
                tool_request_id: request_id.to_string(),
                action,
                reason,
                confidence: 1.0,
                inspector_name: REPETITION_INSPECTOR_NAME.to_string(),
                finding_id: Some(finding_id.to_string()),
            },
            repeat_count,
        ))
    }

    /// BR-30 near-duplicate nudge. Hedged, because the heuristic can be wrong:
    /// a model that really is iterating over distinct inputs should ignore it.
    fn near_dup_warn_reason(tool_name: &str, run: u32) -> String {
        format!(
            "Possible loop: '{tool_name}' has now been called {run} times in a row \
             with only minor argument tweaks (the calls are near-identical once \
             ids and whitespace are ignored). Small edits to the same call rarely \
             produce a different result.{} If you are deliberately iterating over \
             genuinely different inputs, ignore this and continue; otherwise stop \
             tweaking and change approach: use a different tool, re-read what the \
             last result actually said, or explain what is blocking you.",
            decide_repeat_note(tool_name)
        )
    }

    fn near_dup_stop_reason(tool_name: &str, run: u32) -> String {
        format!(
            "Biorouter stopped this tool call: '{tool_name}' has been called {run} \
             times in a row with near-identical arguments (only minor tweaks). The \
             user did NOT decline it; this is an automatic loop guard.{} Change \
             approach: use a different tool, re-read the last result, or explain \
             what is blocking you and stop.",
            decide_repeat_note(tool_name)
        )
    }

    /// BR-30 oscillation nudge (`A/B/A/B`).
    fn oscillation_warn_reason(tool_name: &str, run: u32) -> String {
        format!(
            "Possible loop: your last {run} tool calls alternate between the same \
             two calls (…the most recent being '{tool_name}'), each repeated with \
             the same arguments. An A/B/A/B cycle repeats work rather than making \
             progress. If you are polling for a result that genuinely changes over \
             time, say so and continue; otherwise break the cycle: try a different \
             approach or explain what is blocking you."
        )
    }

    fn oscillation_stop_reason(tool_name: &str, run: u32) -> String {
        format!(
            "Biorouter stopped this tool call: your last {run} tool calls alternate \
             between the same two calls (…the most recent being '{tool_name}'), each \
             with unchanged arguments. The user did NOT decline it; this is an \
             automatic loop guard. Break the cycle: try a different approach, or \
             explain what is blocking you and stop."
        )
    }

    /// BR-30: near-duplicate + oscillation heuristics over the recent call
    /// window. Returns at most one result, the most severe that applies, paired
    /// with the run length that tripped it (BR-67 reports it).
    fn inspect_semantic(
        &self,
        tool_request_id: &str,
        tool_name: &str,
        window: &[InternalToolCall],
        completed: &[InternalToolCall],
        near_dup_completed: &[InternalToolCall],
    ) -> Option<(InspectionResult, u32)> {
        if !self.semantic.enabled {
            return None;
        }

        let (near_dup_run, all_exact) =
            trailing_near_dup_run(window, self.semantic.similarity_threshold);
        // A run of byte-identical calls is the BR-29 guard's business; only flag
        // it here when at least one member differs (an actual argument tweak).
        // One brief for many pieces is how a stage is meant to start.
        let spawn = crate::agents::agent::is_spawn_tool_call(tool_name);
        let near_dup_run = if all_exact || spawn { 0 } else { near_dup_run };
        let oscillation_run = trailing_oscillation_run(window);
        let mut confirmed = near_dup_completed.to_vec();
        confirmed.push(window.last()?.clone());
        let (confirmed_near, confirmed_exact) =
            trailing_near_dup_run(&confirmed, self.semantic.similarity_threshold);
        let confirmed_near = if confirmed_exact || spawn {
            0
        } else {
            confirmed_near.saturating_sub(1)
        };
        let mut confirmed_cycle = completed.to_vec();
        confirmed_cycle.push(window.last()?.clone());
        let confirmed_oscillation = trailing_oscillation_run(&confirmed_cycle).saturating_sub(1);

        let fired = |threshold: Option<u32>, run: u32| -> bool {
            threshold.is_some_and(|at| at > 0 && run >= at)
        };

        let (action, reason, finding_id, run) =
            if fired(self.semantic.near_dup_hard_stop, confirmed_near) {
                (
                    InspectionAction::Deny,
                    Self::near_dup_stop_reason(tool_name, confirmed_near),
                    REPETITION_NEAR_DUP_HARD_FINDING_ID,
                    confirmed_near,
                )
            } else if fired(self.semantic.oscillation_hard_stop, confirmed_oscillation) {
                (
                    InspectionAction::Deny,
                    Self::oscillation_stop_reason(tool_name, confirmed_oscillation),
                    REPETITION_OSCILLATION_HARD_FINDING_ID,
                    confirmed_oscillation,
                )
            } else if fired(self.semantic.near_dup_soft_warn, near_dup_run) {
                (
                    InspectionAction::Warn,
                    Self::near_dup_warn_reason(tool_name, near_dup_run),
                    REPETITION_NEAR_DUP_SOFT_FINDING_ID,
                    near_dup_run,
                )
            } else if fired(self.semantic.oscillation_soft_warn, oscillation_run) {
                (
                    InspectionAction::Warn,
                    Self::oscillation_warn_reason(tool_name, oscillation_run),
                    REPETITION_OSCILLATION_SOFT_FINDING_ID,
                    oscillation_run,
                )
            } else {
                return None;
            };

        Some((
            InspectionResult {
                tool_request_id: tool_request_id.to_string(),
                action,
                reason,
                // Heuristic, not a proof: below the 1.0 the byte-exact guard claims.
                confidence: 0.8,
                inspector_name: REPETITION_INSPECTOR_NAME.to_string(),
                finding_id: Some(finding_id.to_string()),
            },
            run,
        ))
    }

    /// BR-31 hard stage: deny a call to a tool that has already failed the same
    /// way `hard_stop_at` times in a row since the last user turn. Paired with
    /// the failing streak that tripped it (BR-67 reports it).
    fn inspect_failure_loop(
        &self,
        tool_request_id: &str,
        tool_name: &str,
        outcomes: &[ToolOutcome],
    ) -> Option<(InspectionResult, u32)> {
        if !self.failure.enabled {
            return None;
        }
        let hard_stop_at = self.failure.hard_stop_at.filter(|at| *at > 0)?;
        // The calls returned; the error was a tool's inside them, and they
        // handled it. Denying this tool would stop one that works, and for a
        // script it is also the way to every tool the chat reaches through one.
        // The tool inside is stopped instead (`stopped_inner_tools`).
        if latest_handled(outcomes, tool_name).is_some() {
            return None;
        }
        let streak = failing_streak(outcomes, tool_name, self.failure.similarity_threshold);
        if streak < hard_stop_at {
            return None;
        }
        // BR-51: the hard stop rests on "an identical failure cannot become a
        // success" — which is not true of a timeout or a transient dependency
        // error. Denying the call that would finally have worked is a worse
        // failure mode than one more retry, so a retryable streak is nudged, not
        // blocked (unless the operator opted in).
        if !self.failure.deny_retryable && streak_is_retryable(outcomes, tool_name) {
            return None;
        }

        Some((
            InspectionResult {
                tool_request_id: tool_request_id.to_string(),
                action: InspectionAction::Deny,
                reason: failure_stop_reason(tool_name, streak),
                // The tool ran and failed, every time: this is observed, not guessed.
                confidence: 1.0,
                inspector_name: REPETITION_INSPECTOR_NAME.to_string(),
                finding_id: Some(FAILURE_LOOP_HARD_FINDING_ID.to_string()),
            },
            streak,
        ))
    }
}

/// BR-67: report a repetition-guard verdict to the loop-safety trace.
///
/// Only the tool *name*, the stable finding id and the run length that tripped
/// the guard travel; the reason prose (which quotes the model's own framing)
/// never does.
fn emit_repetition_verdict(session_id: &str, tool_name: &str, result: &InspectionResult, run: u32) {
    use crate::observability::loop_safety::{LoopSafetyEvent, LoopSafetyKind};

    let kind = match result.action {
        InspectionAction::Deny => LoopSafetyKind::RepetitionStop,
        _ => LoopSafetyKind::RepetitionWarn,
    };
    let mut event = LoopSafetyEvent::new(kind)
        .session(session_id)
        .tool(tool_name)
        .count(run);
    if let Some(finding_id) = &result.finding_id {
        event = event.finding_id(finding_id);
    }
    crate::observability::loop_safety::emit(event);
}

#[async_trait]
impl ToolInspector for RepetitionInspector {
    fn name(&self) -> &'static str {
        REPETITION_INSPECTOR_NAME
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    async fn inspect(
        &self,
        tool_requests: &[ToolRequest],
        messages: &[Message],
        _biorouter_mode: BioRouterMode,
        session: &crate::session::Session,
    ) -> Result<Vec<InspectionResult>> {
        let mut results = Vec::new();
        if self.soft_warn_at.is_none()
            && self.hard_stop_at.is_none()
            && !self.semantic.enabled
            && !self.failure.enabled
        {
            return Ok(results);
        }

        let RepetitionHistory {
            calls: turn_calls,
            completed,
            near_dup_completed,
            outcomes,
            limit: history_limit,
        } = self.history(messages);
        let mut seen: HashMap<String, u32> = HashMap::new();
        for call in &turn_calls {
            *seen.entry(call.signature()).or_insert(0) += 1;
        }

        let mut window = if self.semantic.enabled {
            turn_calls
        } else {
            Vec::new()
        };

        for tool_request in tool_requests {
            if let Some(call) = InternalToolCall::from_request(tool_request) {
                let count = seen.entry(call.signature()).or_insert(0);
                *count += 1;
                let repeat_count = *count;

                window.push(call);
                if window.len() > history_limit {
                    window.remove(0);
                }

                let tool_name = tool_request
                    .tool_call
                    .as_ref()
                    .map(|tool_call| tool_call.name.to_string())
                    .unwrap_or_else(|_| "unknown".to_string());

                let exact_result = self.inspect_exact(&tool_request.id, &tool_name, repeat_count);

                let failure_result =
                    self.inspect_failure_loop(&tool_request.id, &tool_name, &outcomes);

                let semantic_result = self.inspect_semantic(
                    &tool_request.id,
                    &tool_name,
                    &window,
                    &completed,
                    &near_dup_completed,
                );
                let verdict = [exact_result, failure_result, semantic_result]
                    .into_iter()
                    .flatten()
                    .min_by_key(|(result, _)| match result.action {
                        InspectionAction::Deny => 0,
                        _ => 1,
                    });
                if let Some((result, run)) = verdict {
                    // BR-67: the guard tripping is exactly the moment an operator
                    // needs on the record — which guard, on which tool, at what
                    // run length, and whether the call was stopped or just warned.
                    emit_repetition_verdict(&session.id, &tool_name, &result, run);
                    results.push(result);
                }
            }
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::object;

    /// Live QA, 2026-11-11: five identical `decisions__decide` calls ended the
    /// turn under a red "Model request failed" carrying the agent's own
    /// instructions ("The user did NOT decline it…"). The person now reads one
    /// plain sentence per kind of stop, with the step's short name and the run
    /// that tripped the guard, and the agent keeps its text.
    #[test]
    fn the_person_hears_a_plain_sentence_for_every_hard_stop() {
        let tool = "decisions__decide";
        let stop = |finding: &str, reason: String| InspectionResult {
            tool_request_id: "1".into(),
            action: InspectionAction::Deny,
            reason,
            confidence: 1.0,
            inspector_name: REPETITION_INSPECTOR_NAME.into(),
            finding_id: Some(finding.into()),
        };
        for (result, expected) in [
            (
                stop(
                    REPETITION_HARD_FINDING_ID,
                    RepetitionInspector::hard_stop_reason(tool, 5),
                ),
                "Biorouter stopped the agent repeating the same step (decide, 5 times).",
            ),
            (
                stop(
                    REPETITION_NEAR_DUP_HARD_FINDING_ID,
                    RepetitionInspector::near_dup_stop_reason(tool, 6),
                ),
                "Biorouter stopped the agent repeating nearly the same step (decide, 6 times).",
            ),
            (
                stop(
                    REPETITION_OSCILLATION_HARD_FINDING_ID,
                    RepetitionInspector::oscillation_stop_reason(tool, 8),
                ),
                "Biorouter stopped the agent going back and forth between the same two steps \
                 (decide, 8 calls).",
            ),
            (
                stop(FAILURE_LOOP_HARD_FINDING_ID, failure_stop_reason(tool, 3)),
                "Biorouter stopped the agent retrying a step that keeps failing the same way \
                 (decide, 3 times).",
            ),
        ] {
            let notice = repetition_stop_notice(&result, tool);
            assert_eq!(notice, expected);
            for agent_words in [
                "decisions__decide",
                "did NOT decline",
                "Change approach",
                "'",
            ] {
                assert!(!notice.contains(agent_words), "{notice}");
            }
        }

        // A digit in the tool's own name is not the count.
        let named = "tool2__step_10_times";
        assert_eq!(
            repetition_stop_notice(
                &stop(
                    REPETITION_HARD_FINDING_ID,
                    RepetitionInspector::hard_stop_reason(named, 4),
                ),
                named,
            ),
            "Biorouter stopped the agent repeating the same step (step_10_times, 4 times)."
        );
        // A reason that states no run still yields a sentence, without one.
        assert_eq!(
            repetition_stop_notice(&stop(REPETITION_HARD_FINDING_ID, "stopped".into()), tool),
            "Biorouter stopped the agent repeating the same step (decide)."
        );
    }

    fn call(name: &str, args: Value) -> InternalToolCall {
        InternalToolCall::from_tool_call(&CallToolRequestParams {
            task: None,
            meta: None,
            name: name.to_string().into(),
            arguments: args.as_object().cloned(),
        })
    }

    #[test]
    fn volatile_keys_and_whitespace_normalize_away() {
        let a = call(
            "search",
            object!({"query": "TP53  variants", "request_id": "abc-1"}).into(),
        );
        let b = call(
            "search",
            object!({"query": "TP53 variants", "request_id": "abc-2"}).into(),
        );

        assert!(
            !a.matches(&b),
            "byte-exact comparison must still see a diff"
        );
        assert!(
            a.same_shape(&b),
            "normalization must erase ids + whitespace"
        );
        assert!(a.near_matches(&b, DEFAULT_ARG_SIMILARITY_THRESHOLD));
    }

    #[test]
    fn a_tweaked_long_command_is_a_near_duplicate() {
        let a = call(
            "shell",
            object!({"command": "grep -rn 'fn assemble_turn_context' crates/biorouter/src/agents"})
                .into(),
        );
        let b = call(
            "shell",
            object!({"command": "grep -rn 'fn assemble_turn_context' crates/biorouter/src/agent"})
                .into(),
        );
        assert!(
            a.near_matches(&b, DEFAULT_ARG_SIMILARITY_THRESHOLD),
            "similarity was {}",
            arg_similarity(&a.normalized, &b.normalized)
        );
    }

    // The false-positive that matters: iterating over genuinely different inputs
    // has the same call *shape* but must NOT read as a near-duplicate.
    #[test]
    fn distinct_targets_are_not_near_duplicates() {
        let a = call("read_file", object!({"path": "src/one.rs"}).into());
        let b = call("read_file", object!({"path": "src/two.rs"}).into());
        assert!(!a.near_matches(&b, DEFAULT_ARG_SIMILARITY_THRESHOLD));

        let page1 = call(
            "read_file",
            object!({"path": "big.csv", "offset": 0}).into(),
        );
        let page2 = call(
            "read_file",
            object!({"path": "big.csv", "offset": 500}).into(),
        );
        assert!(
            !page1.near_matches(&page2, DEFAULT_ARG_SIMILARITY_THRESHOLD),
            "pagination is progress, not a loop (similarity {})",
            arg_similarity(&page1.normalized, &page2.normalized)
        );

        let x = call("shell", object!({"command": "pytest test_alpha.py"}).into());
        let y = call("shell", object!({"command": "pytest test_gamma.py"}).into());
        assert!(
            !x.near_matches(&y, DEFAULT_ARG_SIMILARITY_THRESHOLD),
            "similarity was {}",
            arg_similarity(&x.normalized, &y.normalized)
        );
    }

    /// G-1: the same chunks asked of a different decision model are a
    /// different call, not a nudged repeat, however long the shared arguments.
    #[test]
    fn one_replaced_argument_among_many_identical_ones_is_not_a_near_duplicate() {
        let chunks: Vec<Value> = (0..20)
            .map(|i| serde_json::json!({"id": format!("n{i:03}"), "text": format!("synthetic note {i} with enough text to matter")}))
            .collect();
        let decide = |model: &str| {
            call(
                "decisions__decide",
                serde_json::json!({
                    "questions": {"has_ms": {"instructions": "Does the note state MS?"}},
                    "chunks": chunks.clone(),
                    "model": model,
                })
                .as_object()
                .unwrap()
                .clone()
                .into(),
            )
        };
        let (a, b) = (decide("joey-1"), decide("tev1:0.8b"));
        assert!(
            !a.near_matches(&b, DEFAULT_ARG_SIMILARITY_THRESHOLD),
            "similarity was {}",
            arg_similarity(&a.normalized, &b.normalized)
        );
        // A call that adds an argument is a different call too.
        let plain = call(
            "decisions__decide",
            serde_json::json!({"chunks": chunks.clone(), "questions": {"q": {"instructions": "yes?"}}})
                .as_object()
                .unwrap()
                .clone()
                .into(),
        );
        let named = call(
            "decisions__decide",
            serde_json::json!({"chunks": chunks, "questions": {"q": {"instructions": "yes?"}}, "model": "joey-1"})
                .as_object()
                .unwrap()
                .clone()
                .into(),
        );
        assert!(!plain.near_matches(&named, DEFAULT_ARG_SIMILARITY_THRESHOLD));
    }

    #[test]
    fn different_tools_never_match() {
        let a = call("read_file", object!({"path": "a.rs"}).into());
        let b = call("write_file", object!({"path": "a.rs"}).into());
        assert!(!a.near_matches(&b, DEFAULT_ARG_SIMILARITY_THRESHOLD));
        assert!(!a.same_shape(&b));
    }

    #[test]
    fn near_dup_run_anchors_on_the_current_call() {
        // A slowly drifting sequence: each call resembles its predecessor but the
        // first and last are unrelated. It must not accumulate a long run.
        let seq = vec![
            call("shell", object!({"command": "aaaaaaaaaaaaaaaaaaaa"}).into()),
            call("shell", object!({"command": "aaaaaaaaaabbbbbbbbbb"}).into()),
            call("shell", object!({"command": "bbbbbbbbbbbbbbbbbbbb"}).into()),
        ];
        let (run, _) = trailing_near_dup_run(&seq, DEFAULT_ARG_SIMILARITY_THRESHOLD);
        assert_eq!(run, 1);
    }

    #[test]
    fn near_dup_run_reports_whether_the_run_is_byte_exact() {
        let identical = call("search", object!({"query": "TP53"}).into());
        let seq = vec![identical.clone(), identical.clone(), identical];
        let (run, all_exact) = trailing_near_dup_run(&seq, DEFAULT_ARG_SIMILARITY_THRESHOLD);
        assert_eq!(run, 3);
        assert!(all_exact, "a byte-exact run belongs to the BR-29 guard");

        let seq = vec![
            call("search", object!({"query": "TP53  variants"}).into()),
            call("search", object!({"query": "TP53 variants"}).into()),
        ];
        let (run, all_exact) = trailing_near_dup_run(&seq, DEFAULT_ARG_SIMILARITY_THRESHOLD);
        assert_eq!(run, 2);
        assert!(!all_exact);
    }

    #[test]
    fn oscillation_needs_two_full_cycles_of_two_distinct_calls() {
        let a = call("read_file", object!({"path": "a.rs"}).into());
        let b = call("shell", object!({"command": "cargo build"}).into());

        assert_eq!(trailing_oscillation_run(&[a.clone(), b.clone()]), 0);
        assert_eq!(
            trailing_oscillation_run(&[a.clone(), b.clone(), a.clone()]),
            0,
            "A/B/A is one and a half cycles, which is not enough"
        );
        assert_eq!(
            trailing_oscillation_run(&[a.clone(), b.clone(), a.clone(), b.clone()]),
            4
        );
        assert_eq!(
            trailing_oscillation_run(&[
                a.clone(),
                b.clone(),
                a.clone(),
                b.clone(),
                a.clone(),
                b.clone()
            ]),
            6
        );

        // A/A/A/A is plain repetition (BR-29), not oscillation.
        assert_eq!(
            trailing_oscillation_run(&[a.clone(), a.clone(), a.clone(), a.clone()]),
            0
        );
        // A third distinct call breaks the alternation.
        let c = call("shell", object!({"command": "cargo fmt"}).into());
        assert_eq!(trailing_oscillation_run(&[a.clone(), b.clone(), c, b]), 0);
    }

    #[test]
    fn oscillation_ignores_volatile_argument_churn() {
        let a1 = call("poll", object!({"job": "x", "request_id": "1"}).into());
        let b1 = call("wait", object!({"secs": 5, "request_id": "2"}).into());
        let a2 = call("poll", object!({"job": "x", "request_id": "3"}).into());
        let b2 = call("wait", object!({"secs": 5, "request_id": "4"}).into());
        assert_eq!(trailing_oscillation_run(&[a1, b1, a2, b2]), 4);
    }

    // ---------------------------------------------------------------------
    // BR-31: repeated-failing-result / no-progress detector
    // ---------------------------------------------------------------------

    fn failed(tool_name: &str, error: &str) -> ToolOutcome {
        ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: tool_name.to_string(),
            failure: Some(error_signature(error)),
            kind: Some(crate::agents::tool_errors::kind_from_text(error)),
        }
    }

    fn succeeded(tool_name: &str) -> ToolOutcome {
        ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: tool_name.to_string(),
            failure: None,
            kind: None,
        }
    }

    fn error_result(text: &str) -> ToolResult<CallToolResult> {
        Ok(CallToolResult {
            content: vec![rmcp::model::Content::text(text)],
            structured_content: None,
            is_error: Some(true),
            meta: None,
        })
    }

    fn ok_result(text: &str) -> ToolResult<CallToolResult> {
        Ok(CallToolResult {
            content: vec![rmcp::model::Content::text(text)],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        })
    }

    #[test]
    fn error_signature_folds_case_whitespace_and_digit_runs() {
        // The same failure re-run: only a pid and a timestamp differ.
        let first = error_signature("Error: process 4821 failed at 12:03:44\n  exit code 1");
        let second = error_signature("error: process 991 failed at 09:17:02   exit code 1");
        assert_eq!(first, second, "ids and clocks must not fork the signature");

        // A materially different error must not collapse into the same signature.
        assert_ne!(
            error_signature("no such file or directory: config.yaml"),
            error_signature("permission denied: config.yaml")
        );
    }

    #[test]
    fn failing_streak_counts_consecutive_identical_failures_of_one_tool() {
        let outcomes = vec![
            failed("shell", "cargo: command not found"),
            failed("shell", "cargo: command not found"),
            failed("shell", "cargo: command not found"),
        ];
        assert_eq!(
            failing_streak(&outcomes, "shell", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            3
        );
        // A tool that never ran has no streak.
        assert_eq!(
            failing_streak(&outcomes, "read_file", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            0
        );
    }

    #[test]
    fn a_success_or_a_new_error_breaks_the_streak() {
        // Success is progress.
        let outcomes = vec![
            failed("shell", "cargo: command not found"),
            failed("shell", "cargo: command not found"),
            succeeded("shell"),
        ];
        assert_eq!(
            failing_streak(&outcomes, "shell", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            0
        );

        // A *different* error is new information — the model learned something.
        let outcomes = vec![
            failed("shell", "cargo: command not found"),
            failed("shell", "cargo: command not found"),
            failed(
                "shell",
                "error[E0433]: failed to resolve: use of undeclared crate",
            ),
        ];
        assert_eq!(
            failing_streak(&outcomes, "shell", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            1
        );
    }

    #[test]
    fn interleaved_other_tools_neither_reset_nor_hide_a_streak() {
        let outcomes = vec![
            failed("shell", "cargo: command not found"),
            succeeded("read_file"),
            failed("shell", "cargo: command not found"),
            succeeded("read_file"),
            failed("shell", "cargo: command not found"),
        ];
        assert_eq!(
            failing_streak(&outcomes, "shell", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            3,
            "a tool's own failures are the streak; other tools are irrelevant"
        );
    }

    #[test]
    fn nudges_escalate_then_hand_off_to_the_hard_stop() {
        let config = FailureLoopConfig::default();
        let mut outcomes = vec![failed("shell", "cargo: command not found")];
        assert!(
            failure_loop_nudge(&config, &outcomes, "shell").is_none(),
            "one failure is not a loop"
        );

        outcomes.push(failed("shell", "cargo: command not found"));
        assert!(failure_loop_nudge(&config, &outcomes, "shell").is_none());

        outcomes.push(failed("shell", "cargo: command not found"));
        let soft = failure_loop_nudge(&config, &outcomes, "shell").expect("soft nudge at 3");
        assert!(soft.starts_with("No progress"), "{soft}");
        assert!(soft.contains("failed 3 times"), "{soft}");

        outcomes.push(failed("shell", "cargo: command not found"));
        outcomes.push(failed("shell", "cargo: command not found"));
        let escalated =
            failure_loop_nudge(&config, &outcomes, "shell").expect("escalated nudge at 5");
        assert!(
            escalated.starts_with("You are not making progress"),
            "{escalated}"
        );
        assert!(
            escalated.contains("ask the user"),
            "the escalation must offer the honest way out: {escalated}"
        );
        assert!(
            escalated.contains("blocked automatically"),
            "the model must be told the stop is coming: {escalated}"
        );
    }

    #[test]
    fn a_disabled_detector_never_nudges() {
        let outcomes = vec![
            failed("shell", "boom"),
            failed("shell", "boom"),
            failed("shell", "boom"),
            failed("shell", "boom"),
        ];
        assert!(failure_loop_nudge(&FailureLoopConfig::disabled(), &outcomes, "shell").is_none());
    }

    #[test]
    fn outcomes_pair_requests_with_responses_and_reset_at_a_user_turn() {
        let request = |id: &str, name: &str| {
            Message::assistant().with_tool_request(
                id,
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: name.to_string().into(),
                    arguments: None,
                }),
            )
        };

        let messages = vec![
            Message::user().with_text("build it"),
            request("call_1", "shell"),
            Message::user().with_tool_response("call_1", error_result("cargo: command not found")),
            request("call_2", "shell"),
            Message::user().with_tool_response("call_2", ok_result("done")),
        ];

        let outcomes = tool_outcomes_since_last_user_turn(&messages);
        assert_eq!(
            outcomes,
            vec![
                failed("shell", "cargo: command not found"),
                succeeded("shell"),
            ]
        );

        // A genuine user turn is a fresh start: whatever failed before it is not
        // this turn's loop.
        let mut with_new_turn = messages.clone();
        with_new_turn.push(Message::user().with_text("try again"));
        assert!(tool_outcomes_since_last_user_turn(&with_new_turn).is_empty());

        // …but a loop-guard nudge (hidden, agent-authored) must NOT reset it.
        let mut with_nudge = messages;
        with_nudge.push(
            Message::user()
                .with_text("<biorouter-loop-guard>…</biorouter-loop-guard>")
                .with_visibility(false, true),
        );
        assert_eq!(tool_outcomes_since_last_user_turn(&with_nudge).len(), 2);
    }

    #[test]
    fn a_transport_error_counts_as_a_failure() {
        let outcome = tool_outcome(
            "shell",
            &Err(rmcp::model::ErrorData::new(
                rmcp::model::ErrorCode::INTERNAL_ERROR,
                "connection closed",
                None,
            )),
        );
        assert_eq!(outcome.failure.as_deref(), Some("connection closed"));
    }

    // ---------------------------------------------------------------------
    // BR-51: the taxonomy the no-progress detector now reads
    // ---------------------------------------------------------------------

    #[test]
    fn an_outcome_carries_the_class_of_its_failure() {
        let missing = tool_outcome("read_file", &error_result("No such file or directory"));
        assert_eq!(missing.kind, Some(ToolErrorKind::NotFound));
        assert!(!missing.retryable());

        let flaky = tool_outcome("fetch", &error_result("connection reset by peer"));
        assert_eq!(flaky.kind, Some(ToolErrorKind::Transient));
        assert!(flaky.retryable());

        let fine = tool_outcome("shell", &ok_result("done"));
        assert_eq!(fine.kind, None);
        assert!(!fine.retryable());
    }

    /// The BR-51 headline for BR-31: the hard stop rests on "an identical failure
    /// cannot become a success", which is false for a timeout. A run of timeouts
    /// is nudged, never blocked — blocking the retry that would finally have
    /// worked strands the turn.
    #[test]
    fn retryable_streaks_can_be_configured_advisory_only() {
        let config = FailureLoopConfig {
            deny_retryable: false,
            ..FailureLoopConfig::default()
        };
        let inspector = RepetitionInspector::new(None).with_failure_loop(config.clone());
        let outcomes = vec![failed("fetch", "operation timed out"); 6];
        assert_eq!(
            failing_streak(&outcomes, "fetch", DEFAULT_ERROR_SIMILARITY_THRESHOLD),
            6
        );

        // Nudged: the model is told it is hammering something flaky…
        let nudge =
            failure_loop_nudge(&config, &outcomes, "fetch").expect("a six-failure streak nudges");
        assert!(nudge.contains("timeout"), "{nudge}");
        // …and not threatened with a block that will not come.
        assert!(!nudge.contains("blocked"), "{nudge}");

        // …but not denied.
        assert!(inspector
            .inspect_failure_loop("req-1", "fetch", &outcomes)
            .is_none());

        // A hard failure of the same length still is.
        let hard = vec![failed("shell", "cargo: command not found"); 6];
        let (result, streak) = inspector
            .inspect_failure_loop("req-2", "shell", &hard)
            .expect("a hard streak is denied");
        assert!(matches!(result.action, InspectionAction::Deny));
        assert_eq!(streak, 6);
    }

    /// Persistent retryable errors are also evidence when recovery changed nothing.
    #[test]
    fn persistent_retryable_errors_stop_after_the_recovery_window() {
        let inspector =
            RepetitionInspector::new(None).with_failure_loop(FailureLoopConfig::default());
        let outcomes = vec![failed("fetch", "operation timed out"); 6];

        let (result, _) = inspector
            .inspect_failure_loop("req-1", "fetch", &outcomes)
            .expect("persistent unchanged failure is denied by default");
        assert!(matches!(result.action, InspectionAction::Deny));
    }

    #[test]
    fn a_terminal_timeout_operation_respects_an_explicit_no_retry_claim() {
        let mut result =
            CallToolResult::success(vec![rmcp::model::Content::text("Status lookup completed")]);
        result.meta = Some(rmcp::model::Meta(serde_json::json!({"io.biorouter/operation": {
            "version": 1, "id": "fixture", "status": "failed", "error": {
                "code": "job_deadline", "kind": "timeout", "message": "Synthetic deadline expired", "retryable": false
            }
        }}).as_object().unwrap().clone()));
        let outcome = tool_outcome("fixture__status", &Ok(result));
        assert_eq!(outcome.kind, Some(ToolErrorKind::Timeout));
        assert!(!outcome.retryable());
        let outcomes = vec![outcome; 6];
        let config = FailureLoopConfig {
            deny_retryable: false,
            ..FailureLoopConfig::default()
        };
        let inspector = RepetitionInspector::new(None).with_failure_loop(config.clone());
        assert!(inspector
            .inspect_failure_loop("request", "fixture__status", &outcomes)
            .is_some());
        let nudge = failure_loop_nudge(&config, &outcomes, "fixture__status").unwrap();
        assert!(nudge.contains("not retryable"), "{nudge}");
        assert!(!nudge.contains("may recover"), "{nudge}");
    }

    /// An unclassified failure (a `ToolOutcome` built without the taxonomy) must
    /// behave exactly as it did before BR-51: conservatively, as a hard failure.
    #[test]
    fn an_unclassified_failure_is_treated_as_hard() {
        let inspector =
            RepetitionInspector::new(None).with_failure_loop(FailureLoopConfig::default());
        let outcomes = vec![
            ToolOutcome {
                retryable_override: None,
                handled: None,
                tool_name: "fetch".to_string(),
                failure: Some("timed out".to_string()),
                kind: None,
            };
            6
        ];

        assert!(inspector
            .inspect_failure_loop("req-1", "fetch", &outcomes)
            .is_some());
    }

    /// What the browser answers for a protected field, as the loop records it: with the
    /// taxonomy's header, or without it when the taxonomy is off.
    fn protected_result(label: &str, annotated: bool) -> ToolResult<CallToolResult> {
        use biorouter_mcp::protected_fields::{refusal, REPLY};
        let result = Ok(refusal(vec![rmcp::model::Content::text(format!(
            "{REPLY} \"{label}\" is a password field. Only the person fills it in."
        ))]));
        let config = crate::agents::tool_errors::ToolErrorTaxonomyConfig {
            enabled: annotated,
            annotate: annotated,
        };
        crate::agents::tool_errors::annotate_tool_result(result, config).0
    }

    /// The guards the reply loop runs, over the conversation it would hold: refusals on seven
    /// fields let the next field through, and one field asked for again and again is stopped.
    #[tokio::test]
    async fn seven_refused_fields_pass_and_one_refused_field_repeated_is_stopped() {
        let inspector = RepetitionInspector::staged(3, 5);
        let tool = "browser__browser_fill";
        let fill = |field: usize| serde_json::json!({"ref": format!("@s1:e{field}"), "text": "7"});
        let mut messages = vec![Message::user().with_text("Fill in this form")];
        for field in 0..7 {
            let result = protected_result(&format!("Secret question {field}"), true);
            completed_call(&mut messages, tool, fill(field), result);
        }
        let next = inspect_next(&inspector, &messages, tool, fill(7)).await;
        assert!(
            next.iter()
                .all(|finding| finding.action != InspectionAction::Deny),
            "{next:?}"
        );

        let mut messages = vec![Message::user().with_text("Fill in this form")];
        for _ in 0..4 {
            completed_call(
                &mut messages,
                tool,
                fill(1),
                protected_result("Password", true),
            );
        }
        let again = inspect_next(&inspector, &messages, tool, fill(1)).await;
        assert_eq!(again[0].action, InspectionAction::Deny, "{again:?}");
    }

    /// A page with six protected fields is six answers, not six failures of one kind: the next
    /// ordinary field is still filled in, and nothing tells the model its plan is wrong.
    #[test]
    fn refused_protected_fields_do_not_block_the_next_field() {
        let config = FailureLoopConfig::default();
        let inspector = RepetitionInspector::new(None).with_failure_loop(config.clone());
        for (tool, annotated) in [
            ("browser__browser_fill", true),
            ("browser__browser_fill", false),
            ("computercontroller__type_text", true),
        ] {
            let refused: Vec<ToolOutcome> = [
                "Password",
                "New password",
                "Confirm password",
                "PIN",
                "Verification code",
                "Card number",
                "Security code",
            ]
            .into_iter()
            .map(|label| tool_outcome(tool, &protected_result(label, annotated)))
            .collect();
            for outcome in &refused {
                assert!(is_protected_field_refusal(outcome), "{outcome:?}");
                assert!(!outcome.retryable(), "{outcome:?}");
                assert!(crate::agents::mistakes::is_approval_refusal(outcome));
            }
            assert_eq!(
                failing_streak(&refused, tool, config.similarity_threshold),
                0
            );
            assert!(failure_loop_nudge(&config, &refused, tool).is_none());
            assert!(inspector
                .inspect_failure_loop("req", tool, &refused)
                .is_none());

            // A real failure still counts, whatever refusals sit between two of them.
            let mut mixed = Vec::new();
            for outcome in refused.iter().take(6) {
                mixed.push(failed(tool, "Biorouter Browser could not do that: covered"));
                mixed.push(outcome.clone());
            }
            assert_eq!(failing_streak(&mixed, tool, config.similarity_threshold), 6);
            assert!(inspector
                .inspect_failure_loop("req", tool, &mixed)
                .is_some());
        }
    }

    /// Only the browser's own reply reads as a refusal: not another tool's text, and not a
    /// browser failure that quotes the words further in.
    #[test]
    fn only_the_browsers_own_reply_is_a_protected_field_refusal() {
        use biorouter_mcp::protected_fields::REPLY;
        assert!(!is_protected_field_refusal(&failed(
            "shell",
            &format!("{REPLY} nothing to see")
        )));
        assert!(!is_protected_field_refusal(&failed(
            "browser__browser_click",
            &format!("Biorouter Browser could not do that: {REPLY}")
        )));
    }

    fn completed_call(
        messages: &mut Vec<Message>,
        name: &str,
        args: Value,
        result: ToolResult<CallToolResult>,
    ) {
        let id = format!("request_{}", messages.len());
        messages.push(Message::assistant().with_tool_request(
            &id,
            Ok(CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_string().into(),
                arguments: args.as_object().cloned(),
            }),
        ));
        messages.push(Message::user().with_tool_response(&id, result));
    }

    async fn inspect_next(
        inspector: &RepetitionInspector,
        messages: &[Message],
        name: &str,
        args: Value,
    ) -> Vec<InspectionResult> {
        let message = Message::assistant().with_tool_request(
            "next",
            Ok(CallToolRequestParams {
                task: None,
                meta: None,
                name: name.to_string().into(),
                arguments: args.as_object().cloned(),
            }),
        );
        let request = message.content[0].as_tool_request().unwrap().clone();
        inspector
            .inspect(
                &[request],
                messages,
                BioRouterMode::Approve,
                &crate::session::Session::default(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn changed_results_allow_more_than_the_old_call_ceiling() {
        let inspector = RepetitionInspector::staged(3, 5);
        let mut messages = Vec::new();
        for index in 0..250 {
            let start = messages.len();
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "progress.log"}),
                ok_result(&format!("completed item {index}")),
            );
            assert!(tool_progress_since(&messages, start));
            assert!(inspect_next(
                &inspector,
                &messages,
                "read_file",
                serde_json::json!({"path": "progress.log"})
            )
            .await
            .is_empty());
        }
        assert_eq!(call_observations(&messages, LOOP_WINDOW).len(), LOOP_WINDOW);
    }

    #[tokio::test]
    async fn unchanged_successes_warn_then_stop() {
        let inspector = RepetitionInspector::staged(3, 5);
        let mut messages = Vec::new();
        for _ in 0..2 {
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "main.rs"}),
                ok_result("unchanged"),
            );
        }
        let warning = inspect_next(
            &inspector,
            &messages,
            "read_file",
            serde_json::json!({"path": "main.rs"}),
        )
        .await;
        assert_eq!(warning[0].action, InspectionAction::Warn);
        for _ in 0..2 {
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "main.rs"}),
                ok_result("unchanged"),
            );
        }
        let stopped = inspect_next(
            &inspector,
            &messages,
            "read_file",
            serde_json::json!({"path": "main.rs"}),
        )
        .await;
        assert_eq!(stopped[0].action, InspectionAction::Deny);
        assert!(!tool_progress_since(&messages, messages.len() - 1));
    }

    /// A `decide` result as the tool returns it: a fresh batch id and time
    /// on every call, around what was decided.
    fn decide_result(run: usize, passed: usize) -> ToolResult<CallToolResult> {
        Ok(CallToolResult {
            content: vec![rmcp::model::Content::text(format!(
                "decide: 30 chunks x 1 question with tev1:0.8b (private) in {run}.1 s: 30 \
                 decided, 0 failed."
            ))],
            structured_content: Some(serde_json::json!({
                "kind": "decide_batch",
                "batchId": format!("019a-batch-{run}"),
                "elapsedMs": 1000 + run,
                "chunks": 30,
                "decided": 30,
                "questions": [{"name": "has_ms", "passed": passed}],
                "lowConfidenceIds": ["n03", "n07"],
            })),
            is_error: Some(false),
            meta: None,
        })
    }

    /// Live QA, 2026-11-11: an agent re-ran the same 30-note decide 24 times.
    /// Every result named a new batch id and time, so each read as a changed
    /// result and the guard never fired. A decide over the same chunks gives
    /// the same answer, so it is now compared by what it decided, and the
    /// agent is told the result is the same and how to get a second look.
    #[tokio::test]
    async fn an_identical_successful_decide_is_a_repeat_whatever_its_batch_id() {
        let inspector = RepetitionInspector::staged(3, 5);
        let args = serde_json::json!({
            "questions": {"has_ms": {"instructions": "MS?"}},
            "chunks": [{"id": "n01", "text": "note"}],
        });
        let decide = "decisions__decide";
        let mut messages = Vec::new();
        for run in 0..2 {
            let start = messages.len();
            completed_call(&mut messages, decide, args.clone(), decide_result(run, 12));
            assert_eq!(
                tool_progress_since(&messages, start),
                run == 0,
                "only the first run is new: run {run}"
            );
        }
        let warning = inspect_next(&inspector, &messages, decide, args.clone()).await;
        assert_eq!(warning[0].action, InspectionAction::Warn);
        assert_eq!(
            warning[0].finding_id.as_deref(),
            Some(REPETITION_SOFT_FINDING_ID)
        );
        for words in [
            "the result you already have",
            "low-confidence ids",
            "`only_ids`",
            "`escalate`",
        ] {
            assert!(warning[0].reason.contains(words), "{}", warning[0].reason);
        }
        for run in 2..4 {
            completed_call(&mut messages, decide, args.clone(), decide_result(run, 12));
        }
        let stopped = inspect_next(&inspector, &messages, decide, args.clone()).await;
        assert_eq!(stopped[0].action, InspectionAction::Deny);
        assert!(
            stopped[0].reason.contains("`escalate`"),
            "{}",
            stopped[0].reason
        );
        assert_eq!(
            repetition_stop_notice(&stopped[0], decide),
            "Biorouter stopped the agent repeating the same step (decide, 5 times)."
        );

        // A decide that answered differently (a retry after a timeout that
        // now decided more) is progress, and clears the count.
        let start = messages.len();
        completed_call(&mut messages, decide, args.clone(), decide_result(9, 13));
        assert!(tool_progress_since(&messages, start));
        assert!(inspect_next(&inspector, &messages, decide, args)
            .await
            .is_empty());
    }

    /// The decide note is for decide alone; another tool's warning is as it
    /// was, and a result with no structured content is compared as before.
    #[test]
    fn only_decide_gets_the_decide_note_and_its_own_fingerprint() {
        assert!(
            !RepetitionInspector::soft_warn_reason("read_file", 3, Some(5)).contains("only_ids")
        );
        assert!(RepetitionInspector::hard_stop_reason("decisions__decide", 5).contains("only_ids"));
        let plain = |text: &str| CallToolResult {
            content: vec![rmcp::model::Content::text(text)],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        };
        assert_ne!(
            call_result_fingerprint("decisions__decide", &plain("in 1.1 s")),
            call_result_fingerprint("decisions__decide", &plain("in 2.1 s")),
            "no structured summary: compared by its text, as any tool is"
        );
        let a = decide_result(1, 12).unwrap();
        let b = decide_result(2, 12).unwrap();
        assert_eq!(
            call_result_fingerprint("decisions__decide", &a),
            call_result_fingerprint("decisions__decide", &b)
        );
        assert_ne!(
            call_result_fingerprint("other__tool", &a),
            call_result_fingerprint("other__tool", &b),
            "another tool's batch id is still part of its result"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn distinct_successful_shell_targets_remain_advisory() {
        let inspector = RepetitionInspector::staged(3, 5);
        let directory = tempfile::tempdir().unwrap();
        let mut messages = Vec::new();
        for index in 1..=12 {
            let target = format!(
                "output/this-is-a-long-common-prefix-for-distinct-batch-directories/part-{index}"
            );
            let args = serde_json::json!({"command": format!("mkdir -p {target}")});
            let findings =
                inspect_next(&inspector, &messages, "developer__shell", args.clone()).await;
            assert!(
                findings
                    .iter()
                    .all(|finding| finding.action == InspectionAction::Warn),
                "distinct target {index} must be allowed: {findings:?}"
            );
            let output = std::process::Command::new("mkdir")
                .current_dir(directory.path())
                .args(["-p", &target])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            assert!(directory.path().join(&target).is_dir());
            completed_call(
                &mut messages,
                "developer__shell",
                args,
                ok_result(std::str::from_utf8(&output.stdout).unwrap()),
            );
        }
    }

    #[test]
    fn similar_successful_new_inputs_are_progress() {
        let mut messages = Vec::new();
        let prefix = "output/this-is-a-long-common-prefix-for-distinct-batch-directories/part-";
        for index in 1..=2 {
            let start = messages.len();
            completed_call(
                &mut messages,
                "developer__shell",
                serde_json::json!({"command": format!("mkdir -p {prefix}{index}")}),
                ok_result(""),
            );
            assert!(tool_progress_since(&messages, start), "input {index}");
            assert!(tool_progress_for_responses(
                &messages,
                &HashSet::from([format!("request_{start}")])
            ));
        }
    }

    #[tokio::test]
    async fn unchanged_successful_similar_input_cycle_still_stops() {
        let inspector = RepetitionInspector::new(None).with_semantic(SemanticLoopConfig::default());
        let mut messages = Vec::new();
        let prefix = "output/this-is-a-long-common-prefix-for-distinct-batch-directories/part-";
        for index in 0..8 {
            completed_call(
                &mut messages,
                "developer__shell",
                serde_json::json!({"command": format!("mkdir -p {prefix}{}", index % 2)}),
                ok_result(if index % 2 == 0 { "A" } else { "B" }),
            );
            if index >= 2 {
                assert!(!tool_progress_since(&messages, messages.len() - 1));
            }
        }
        let warning = inspect_next(
            &inspector,
            &messages,
            "developer__shell",
            serde_json::json!({"command": format!("mkdir -p {prefix}0")}),
        )
        .await;
        assert_eq!(warning[0].action, InspectionAction::Warn);
        assert!(!tool_progress_since(&messages, messages.len() - 1));
        completed_call(
            &mut messages,
            "developer__shell",
            serde_json::json!({"command": format!("mkdir -p {prefix}0")}),
            ok_result("A"),
        );
        let stopped = inspect_next(
            &inspector,
            &messages,
            "developer__shell",
            serde_json::json!({"command": format!("mkdir -p {prefix}1")}),
        )
        .await;
        assert_eq!(stopped[0].action, InspectionAction::Deny);
        assert!(matches!(
            stopped[0].finding_id.as_deref(),
            Some(REPETITION_NEAR_DUP_HARD_FINDING_ID | REPETITION_OSCILLATION_HARD_FINDING_ID)
        ));
        assert!(!tool_progress_since(&messages, messages.len() - 1));
    }

    #[tokio::test]
    async fn unchanged_oscillation_stops_but_changing_results_do_not() {
        let inspector = RepetitionInspector::new(None).with_semantic(SemanticLoopConfig::default());
        let mut messages = Vec::new();
        for index in 0..8 {
            let name = if index % 2 == 0 { "inspect" } else { "check" };
            completed_call(
                &mut messages,
                name,
                serde_json::json!({"id": 1}),
                ok_result(name),
            );
        }
        let stopped = inspect_next(
            &inspector,
            &messages,
            "inspect",
            serde_json::json!({"id": 1}),
        )
        .await;
        assert_eq!(
            stopped[0].finding_id.as_deref(),
            Some(REPETITION_OSCILLATION_HARD_FINDING_ID)
        );
        completed_call(
            &mut messages,
            "check",
            serde_json::json!({"id": 1}),
            ok_result("new result"),
        );
        assert!(inspect_next(
            &inspector,
            &messages,
            "inspect",
            serde_json::json!({"id": 1})
        )
        .await
        .is_empty());
    }

    #[tokio::test]
    async fn identified_active_jobs_can_be_polled_without_a_turn_cutoff() {
        let inspector = RepetitionInspector::staged(3, 5);
        let mut messages = Vec::new();
        for _ in 0..250 {
            let mut result = ok_result("no new output").unwrap();
            result.structured_content =
                Some(serde_json::json!({"job_id": "build-1", "status": "running"}));
            completed_call(
                &mut messages,
                "job_status",
                serde_json::json!({"job_id": "build-1"}),
                Ok(result),
            );
        }
        assert!(inspect_next(
            &inspector,
            &messages,
            "job_status",
            serde_json::json!({"job_id": "build-1"})
        )
        .await
        .is_empty());
        assert!(tool_progress_since(&messages, messages.len() - 1));
        let shell = call(
            "developer__shell_status",
            serde_json::json!({"job_id": "shell-1"}),
        );
        assert!(active_job_result(&shell, &ok_result("job shell-1 [test], status: running (60s elapsed)\nnew output since last check:\n(no new output)").unwrap()));
        assert!(!active_job_result(
            &shell,
            &ok_result("job another [test], status: running (60s elapsed)").unwrap()
        ));
    }

    fn operation_result(status: &str, nested: bool) -> CallToolResult {
        let operation = serde_json::json!({"version": 1, "id": "build-1", "status": status});
        let meta = if nested {
            serde_json::json!({"biorouter/tool-calls": [{
                "tool": "fixture__status", "status": "ok", "args": "{}", "operation": operation
            }]})
        } else {
            serde_json::json!({"io.biorouter/operation": operation})
        };
        let mut result = ok_result("Status lookup completed").unwrap();
        result.meta = Some(rmcp::model::Meta(meta.as_object().unwrap().clone()));
        result
    }

    #[tokio::test]
    async fn metadata_only_active_operations_allow_direct_and_nested_long_polling() {
        let inspector = RepetitionInspector::staged(3, 5);
        for (name, nested) in [
            ("fixture__status", false),
            ("code_execution__execute_code", true),
            ("execute_code", true),
        ] {
            let args = if nested {
                serde_json::json!({"code": "record_result(status({job_id: 'build-1'}))"})
            } else {
                serde_json::json!({"job_id": "build-1"})
            };
            for status in ["queued", "running"] {
                let mut messages = Vec::new();
                for _ in 0..250 {
                    completed_call(
                        &mut messages,
                        name,
                        args.clone(),
                        Ok(operation_result(status, nested)),
                    );
                }
                assert!(inspect_next(&inspector, &messages, name, args.clone())
                    .await
                    .is_empty());
                assert!(tool_progress_since(&messages, messages.len() - 1));
            }
        }
    }

    #[tokio::test]
    async fn terminal_operation_metadata_does_not_keep_a_loop_alive() {
        let inspector = RepetitionInspector::staged(3, 5);
        for nested in [false, true] {
            let name = if nested {
                "code_execution__execute_code"
            } else {
                "fixture__status"
            };
            for status in ["completed", "failed", "cancelled"] {
                let mut messages = Vec::new();
                for _ in 0..5 {
                    completed_call(
                        &mut messages,
                        name,
                        serde_json::json!({}),
                        Ok(operation_result(status, nested)),
                    );
                }
                let verdict =
                    inspect_next(&inspector, &messages, name, serde_json::json!({})).await;
                assert_eq!(verdict[0].action, InspectionAction::Deny);
                assert!(!tool_progress_since(&messages, messages.len() - 1));
            }
        }
    }

    fn mixed_operation_result(status: &str) -> CallToolResult {
        let mut result = operation_result(status, true);
        result.meta.as_mut().unwrap().get_mut("biorouter/tool-calls").unwrap().as_array_mut().unwrap().push(serde_json::json!({
            "tool": "fixture__status", "status": "ok", "args": "{}", "operation": {
                "version": 1, "id": "failed-job", "status": "failed", "error": {
                    "code": "job_failed", "kind": "tool_failure", "message": "Synthetic job failed", "retryable": false
                }
            }
        }));
        result
    }

    #[tokio::test]
    async fn a_failed_operation_does_not_interrupt_another_identified_active_job() {
        let inspector = RepetitionInspector::new(None)
            .with_semantic(SemanticLoopConfig::default())
            .with_failure_loop(FailureLoopConfig::default());
        let name = "code_execution__execute_code";
        let args = serde_json::json!({"code": "record_result(statuses())"});
        let mut messages = Vec::new();
        for _ in 0..250 {
            completed_call(
                &mut messages,
                name,
                args.clone(),
                Ok(mixed_operation_result("running")),
            );
        }
        assert!(inspect_next(&inspector, &messages, name, args.clone())
            .await
            .is_empty());
        assert!(tool_progress_since(&messages, messages.len() - 1));
        let observations = call_observations(&messages, LOOP_WINDOW);
        assert!(observations
            .last()
            .unwrap()
            .outcome
            .as_ref()
            .unwrap()
            .failure
            .is_some());
        assert!(observations.last().unwrap().fingerprint.is_none());
        for index in 0..6 {
            let mut result = mixed_operation_result("completed");
            result.content = vec![rmcp::model::Content::text(format!(
                "lookup iteration {index}"
            ))];
            completed_call(&mut messages, name, args.clone(), Ok(result));
        }
        let verdict = inspect_next(&inspector, &messages, name, args).await;
        assert_eq!(verdict[0].action, InspectionAction::Deny);
        assert_eq!(
            verdict[0].finding_id.as_deref(),
            Some(FAILURE_LOOP_HARD_FINDING_ID)
        );
        assert!(!tool_progress_since(&messages, messages.len() - 1));
    }

    #[tokio::test]
    async fn transport_errors_cannot_claim_an_active_operation() {
        let inspector = RepetitionInspector::staged(3, 5);
        for nested in [false, true] {
            let name = if nested {
                "code_execution__execute_code"
            } else {
                "fixture__status"
            };
            let args = serde_json::json!({"job_id": "build-1"});
            let mut messages = Vec::new();
            for _ in 0..5 {
                let mut result = operation_result("running", nested);
                result.is_error = Some(true);
                completed_call(&mut messages, name, args.clone(), Ok(result));
            }
            let verdict = inspect_next(&inspector, &messages, name, args).await;
            assert_eq!(verdict[0].action, InspectionAction::Deny);
            assert!(!tool_progress_since(&messages, messages.len() - 1));
        }
    }

    #[test]
    fn a_job_start_is_not_a_status_observation() {
        let mut result = operation_result("running", false);
        result.meta.as_mut().unwrap().0.insert(
            "io.biorouter/job".into(),
            serde_json::json!({"version": 1, "id": "build-1"}),
        );
        let args = serde_json::json!({"job_id": "build-1"});
        let start = call("fixture__start", args);
        assert!(!active_job_result(&start, &result));
        assert!(!active_operation_result(&start, &result));
    }

    #[test]
    fn nested_active_metadata_requires_the_builtin_dispatcher() {
        let result = operation_result("running", true);
        assert!(!active_job_result(
            &call("fixture__read_json", serde_json::json!({})),
            &result
        ));
        for name in ["code_execution__execute_code", "execute_code"] {
            assert!(active_job_result(
                &call(name, serde_json::json!({})),
                &result
            ));
        }
    }

    #[tokio::test]
    async fn running_prose_or_unidentified_status_does_not_disable_the_guards() {
        let inspector = RepetitionInspector::staged(3, 5);
        for text in [
            "the word running appears in this file",
            r#"{"status":"running"}"#,
        ] {
            let mut messages = Vec::new();
            for _ in 0..5 {
                completed_call(
                    &mut messages,
                    "read_file",
                    serde_json::json!({"path": "main.rs"}),
                    ok_result(text),
                );
            }
            let results = inspect_next(
                &inspector,
                &messages,
                "read_file",
                serde_json::json!({"path": "main.rs"}),
            )
            .await;
            assert_eq!(results[0].action, InspectionAction::Deny);
        }
    }

    #[tokio::test]
    async fn a_successful_repair_allows_retrying_a_previously_failing_tool() {
        let inspector =
            RepetitionInspector::new(None).with_failure_loop(FailureLoopConfig::default());
        let mut messages = Vec::new();
        for _ in 0..6 {
            completed_call(
                &mut messages,
                "shell",
                serde_json::json!({"command": "cargo build"}),
                error_result("cargo: command not found"),
            );
        }
        assert_eq!(
            inspect_next(
                &inspector,
                &messages,
                "shell",
                serde_json::json!({"command": "cargo build"})
            )
            .await[0]
                .action,
            InspectionAction::Deny
        );
        completed_call(
            &mut messages,
            "text_editor",
            serde_json::json!({"command": "replace", "path": "toolchain.env"}),
            ok_result("updated toolchain path"),
        );
        assert!(inspect_next(
            &inspector,
            &messages,
            "shell",
            serde_json::json!({"command": "cargo build"})
        )
        .await
        .is_empty());
    }

    #[tokio::test]
    async fn configured_thresholds_larger_than_the_default_window_are_respected() {
        let inspector = RepetitionInspector::new(Some(30));
        let mut messages = Vec::new();
        for _ in 0..30 {
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "main.rs"}),
                ok_result("unchanged"),
            );
        }
        let results = inspect_next(
            &inspector,
            &messages,
            "read_file",
            serde_json::json!({"path": "main.rs"}),
        )
        .await;
        assert_eq!(results[0].action, InspectionAction::Deny);
    }

    #[tokio::test]
    async fn semantic_default_warning_has_a_recovery_window_before_stopping() {
        let inspector = RepetitionInspector::new(None).with_semantic(SemanticLoopConfig::default());
        let mut messages = Vec::new();
        let prefix = "same long search command argument ".repeat(8);
        for index in 0..8 {
            let args = serde_json::json!({"command": format!("{prefix}{index}")});
            let results = inspect_next(&inspector, &messages, "shell", args.clone()).await;
            if index >= 3 {
                assert_eq!(results[0].action, InspectionAction::Warn);
            } else {
                assert!(results.is_empty());
            }
            completed_call(&mut messages, "shell", args, error_result("no matches"));
        }
        let args = serde_json::json!({"command": format!("{prefix}8")});
        let stopped = inspect_next(&inspector, &messages, "shell", args.clone()).await;
        assert_eq!(
            stopped[0].finding_id.as_deref(),
            Some(REPETITION_NEAR_DUP_HARD_FINDING_ID)
        );
        let warn_only = RepetitionInspector::new(None).with_semantic(SemanticLoopConfig {
            near_dup_hard_stop: None,
            ..SemanticLoopConfig::default()
        });
        assert_eq!(
            inspect_next(&warn_only, &messages, "shell", args).await[0].action,
            InspectionAction::Warn
        );
    }

    /// A stage starts with one brief for many pieces: calls that differ in a
    /// name are not a loop, and neither are the pieces a full queue refused when
    /// they are started again. Any other failure of the spawn still counts, and
    /// any other tool is judged as before.
    #[tokio::test]
    async fn a_stage_of_like_spawns_is_not_a_loop_and_neither_is_a_full_queue() {
        let inspector = RepetitionInspector::staged(3, 5);
        let spawn = "workspace__subagent";
        let brief = "Read /w/review/brief.md. Answer in the form it gives, with pages. ".repeat(8);
        let piece = |index: usize| {
            let name = char::from(b'a' + index as u8);
            serde_json::json!({ "instructions": format!("{brief}Your paper is {name}.pdf") })
        };
        let refusal = |kind: &str| {
            Err(rmcp::model::ErrorData {
                code: rmcp::model::ErrorCode::INVALID_PARAMS,
                message: "Not started: 64 subagents are running or queued.".into(),
                data: Some(serde_json::json!({ "kind": kind })),
            })
        };

        // All of a stage in one message, as it is meant to start.
        let stage = |tool: &str| -> Vec<ToolRequest> {
            let start = |message: Message, index: usize| {
                let call = CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: tool.to_string().into(),
                    arguments: piece(index).as_object().cloned(),
                };
                message.with_tool_request(format!("call-{index}"), Ok(call))
            };
            let message = (0..24).fold(Message::assistant(), start);
            let calls = message.content.iter();
            calls
                .filter_map(|call| call.as_tool_request().cloned())
                .collect()
        };
        let session = crate::session::Session::default();
        let auto = BioRouterMode::Auto;
        let calls = stage(spawn);
        let verdict = inspector
            .inspect(&calls, &[], auto, &session)
            .await
            .unwrap();
        assert!(verdict.is_empty(), "{verdict:?}");
        let calls = stage("fetch");
        let verdict = inspector
            .inspect(&calls, &[], auto, &session)
            .await
            .unwrap();
        assert!(
            verdict
                .iter()
                .any(|result| result.action == InspectionAction::Warn),
            "another tool is judged as before: {verdict:?}"
        );

        // The queue was full for twelve; the twelve are started again.
        let mut messages = Vec::new();
        for index in 0..12 {
            completed_call(&mut messages, spawn, piece(index), refusal("transient"));
        }
        for index in 0..12 {
            let verdict = inspect_next(&inspector, &messages, spawn, piece(index)).await;
            assert!(verdict.is_empty(), "refused piece {index}: {verdict:?}");
        }
        for index in 12..18 {
            completed_call(&mut messages, spawn, piece(index), refusal("invalid_args"));
        }
        let verdict = inspect_next(&inspector, &messages, spawn, piece(18)).await;
        assert_eq!(
            verdict[0].finding_id.as_deref(),
            Some(FAILURE_LOOP_HARD_FINDING_ID)
        );
    }

    #[test]
    fn successful_pagination_is_progress_but_metadata_only_changes_are_not() {
        let mut messages = Vec::new();
        for page in 0..50 {
            let start = messages.len();
            completed_call(
                &mut messages,
                "list_pages",
                serde_json::json!({"page": page}),
                ok_result(&format!("page {page}")),
            );
            assert!(tool_progress_since(&messages, start));
        }
        let mut result = ok_result("unchanged").unwrap();
        result.structured_content = Some(serde_json::json!({"timestamp": "first"}));
        completed_call(
            &mut messages,
            "read",
            serde_json::json!({"id": 1}),
            Ok(result.clone()),
        );
        let start = messages.len();
        result.structured_content = Some(serde_json::json!({"timestamp": "second"}));
        completed_call(
            &mut messages,
            "read",
            serde_json::json!({"id": 1}),
            Ok(result),
        );
        assert!(!tool_progress_since(&messages, start));
        for timestamp in ["first", "second"] {
            let start = messages.len();
            completed_call(
                &mut messages,
                "read_json",
                serde_json::json!({"id": 1}),
                ok_result(
                    &serde_json::json!({"timestamp": timestamp, "value": "same"}).to_string(),
                ),
            );
            if timestamp == "second" {
                assert!(!tool_progress_since(&messages, start));
            }
        }
    }

    #[test]
    fn configured_failure_warnings_above_the_default_history_window_are_reachable() {
        let config = FailureLoopConfig {
            soft_warn_at: Some(30),
            escalate_at: Some(35),
            hard_stop_at: Some(40),
            ..FailureLoopConfig::default()
        };
        let mut messages = Vec::new();
        for count in 1..=250 {
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "missing.rs"}),
                error_result("No such file or directory"),
            );
            let outcomes = tool_outcomes_since_last_progress(&messages, &config);
            assert_eq!(outcomes.len(), count.min(40));
            if count == 29 {
                assert!(failure_loop_nudge(&config, &outcomes, "read_file").is_none());
            } else if count == 30 {
                let warning = failure_loop_nudge(&config, &outcomes, "read_file").unwrap();
                assert!(warning.contains("failed 30 times"), "{warning}");
                assert!(!warning.contains("earlier warning"), "{warning}");
            } else if count == 40 {
                let warning = failure_loop_nudge(&config, &outcomes, "read_file").unwrap();
                assert!(warning.contains("failed 40 times"), "{warning}");
                assert!(warning.contains("earlier warning"), "{warning}");
                let inspector = RepetitionInspector::new(None).with_failure_loop(config.clone());
                assert!(inspector
                    .inspect_failure_loop("next", "read_file", &outcomes)
                    .is_some());
            }
        }
    }

    #[tokio::test]
    async fn retryable_failures_allow_transient_recovery_before_the_hard_stage() {
        let inspector =
            RepetitionInspector::new(None).with_failure_loop(FailureLoopConfig::default());
        let mut messages = Vec::new();
        for _ in 0..3 {
            completed_call(
                &mut messages,
                "fetch",
                serde_json::json!({"url": "https://example.test/data"}),
                error_result("HTTP 429 rate limit exceeded"),
            );
        }
        assert!(inspect_next(
            &inspector,
            &messages,
            "fetch",
            serde_json::json!({"url": "https://example.test/data"})
        )
        .await
        .is_empty());
        completed_call(
            &mut messages,
            "fetch",
            serde_json::json!({"url": "https://example.test/data"}),
            ok_result("new data"),
        );
        for _ in 0..3 {
            completed_call(
                &mut messages,
                "fetch",
                serde_json::json!({"url": "https://example.test/data"}),
                error_result("HTTP 429 rate limit exceeded"),
            );
        }
        assert!(inspect_next(
            &inspector,
            &messages,
            "fetch",
            serde_json::json!({"url": "https://example.test/data"})
        )
        .await
        .is_empty());
    }

    #[tokio::test]
    async fn unobserved_distinct_batch_calls_are_not_semantically_denied() {
        let inspector = RepetitionInspector::new(None).with_semantic(SemanticLoopConfig::default());
        let prefix = "read a long distinct-input search ".repeat(8);
        let requests = (0..20)
            .map(|index| {
                let message = Message::assistant().with_tool_request(
                    format!("batch-{index}"),
                    Ok(CallToolRequestParams {
                        task: None,
                        meta: None,
                        name: "search".into(),
                        arguments: Some(
                            serde_json::from_value(
                                serde_json::json!({"query": format!("{prefix}{index}")}),
                            )
                            .unwrap(),
                        ),
                    }),
                );
                message.content[0].as_tool_request().unwrap().clone()
            })
            .collect::<Vec<_>>();
        let results = inspector
            .inspect(
                &requests,
                &[],
                BioRouterMode::Approve,
                &crate::session::Session::default(),
            )
            .await
            .unwrap();
        assert!(results
            .iter()
            .all(|result| result.action == InspectionAction::Warn));
    }

    #[tokio::test]
    async fn a_configured_soft_warning_works_with_the_hard_stage_disabled() {
        let inspector = RepetitionInspector::staged(30, 0)
            .with_semantic(SemanticLoopConfig::disabled())
            .with_failure_loop(FailureLoopConfig::disabled());
        let mut messages = Vec::new();
        for _ in 0..29 {
            completed_call(
                &mut messages,
                "read_file",
                serde_json::json!({"path": "main.rs"}),
                ok_result("unchanged"),
            );
        }
        let results = inspect_next(
            &inspector,
            &messages,
            "read_file",
            serde_json::json!({"path": "main.rs"}),
        )
        .await;
        assert_eq!(results[0].action, InspectionAction::Warn);
        assert!(!results[0].reason.contains("stopped automatically"));
    }

    #[test]
    fn response_identity_detects_progress_after_a_history_rewrite() {
        let mut messages = Vec::new();
        for index in 0..30 {
            completed_call(
                &mut messages,
                "read",
                serde_json::json!({"id": index}),
                ok_result("old data"),
            );
        }
        let old_length = messages.len();
        completed_call(
            &mut messages,
            "read",
            serde_json::json!({"id": "new"}),
            ok_result("new data"),
        );
        let response_id = messages.last().unwrap().content[0]
            .as_tool_response()
            .unwrap()
            .id
            .clone();
        let response_ids = HashSet::from([response_id]);
        let rewritten = messages.split_off(old_length);
        assert!(!tool_progress_since(&rewritten, old_length));
        assert!(tool_progress_for_responses(&rewritten, &response_ids));
        assert!(!tool_progress_for_responses(
            &rewritten,
            &HashSet::from(["unrelated".to_string()])
        ));
    }
}
