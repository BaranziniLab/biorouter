use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use async_stream::try_stream;
use futures::stream::{self, BoxStream};
use futures::{Stream, StreamExt};
use tokio::sync::{oneshot, Mutex};
use tokio_util::sync::CancellationToken;

use crate::config::permission::PermissionLevel;
use crate::mcp_utils::ToolResult;
use crate::pending_user_action::{CardEnding, PendingUserActions};
use crate::permission::{Permission, PermissionConfirmation};
use rmcp::model::{Content, ServerNotification};

// ToolCallResult combines the result of a tool call with an optional notification stream that
// can be used to receive notifications from the tool.
pub struct ToolCallResult {
    pub result: Box<dyn Future<Output = ToolResult<rmcp::model::CallToolResult>> + Send + Unpin>,
    pub notification_stream: Option<Box<dyn Stream<Item = ServerNotification> + Send + Unpin>>,
}

impl From<ToolResult<rmcp::model::CallToolResult>> for ToolCallResult {
    fn from(result: ToolResult<rmcp::model::CallToolResult>) -> Self {
        Self {
            result: Box::new(futures::future::ready(result)),
            notification_stream: None,
        }
    }
}

use super::agent::{tool_stream, ToolStream};
use super::install_retry_approval::InstallRetryCall;
use super::session_confirmation::{
    SessionApproval, SessionApprovedTool, SkillSearch, SESSION_APPROVAL_DISPATCH,
};
use crate::agents::Agent;
use crate::conversation::message::{
    ActionRequired, ActionRequiredData, Message, MessageContent, ToolRequest,
};
use crate::session::Session;
use crate::tool_inspection::get_security_finding_id_from_results;

/// What the model is told of a refusal that no person gave on the call's own card: a
/// hook, a standing permission or an ancestor agent said no, or the card was dismissed
/// or nobody answered it. It does not say that a person declined, because none did. A
/// person's own no is [`person_declined_response`].
pub const DECLINED_RESPONSE: &str = "Nobody allowed this tool call, so it was not run. \
    DO NOT attempt to call this tool again. \
    If there are no alternative methods to proceed, clearly explain the situation and STOP.";

/// How the answer to a call starts when a person refused it on its approval card, and
/// only then. No other refusal says that the user declined. The checklist check
/// (`planning_gate`) reads it with [`says_a_person_declined`] and does not send the
/// model back to finish work that a person stopped.
pub(crate) const PERSON_DECLINED_START: &str =
    "The user has declined to run this tool. Their answer is about this one operation:";

/// The most of an operation a decline repeats.
const MAX_DECLINED_OPERATION: usize = 300;

/// What the model is told when a person declined a call.
///
/// It names the operation, because a script may have made several calls and
/// "this tool" does not say which. It rules out the same operation by another
/// route, and nothing else: work that does not need it may go on. Clients and the
/// mistake tracker recognise the first sentence. One function for a direct call and
/// a script's call, so the two read alike.
pub(crate) fn person_declined_response(
    tool_name: &str,
    arguments: Option<&rmcp::model::JsonObject>,
    request_id: &str,
    inspection_results: &[crate::tool_inspection::InspectionResult],
) -> String {
    // Only the two inspectors that describe the command itself are quoted. What
    // another one told the person may hold text the model must not see.
    let flagged = inspection_results.iter().find(|result| {
        result.tool_request_id == request_id
            && matches!(
                result.action,
                crate::tool_inspection::InspectionAction::RequireApproval(_)
            )
            && matches!(
                result.inspector_name.as_str(),
                crate::security::sensitive_ops::SENSITIVE_OPS_INSPECTOR_NAME
                    | crate::security::security_inspector::SECURITY_INSPECTOR_NAME
            )
            && !result.reason.trim().is_empty()
    });
    let argument = || {
        ["command", "path"]
            .into_iter()
            .find_map(|key| arguments?.get(key)?.as_str())
    };
    let operation = if let Some(result) = flagged {
        format!("{tool_name}, flagged as \"{}\"", shortened(&result.reason))
    } else if let Some(argument) = argument() {
        format!("{tool_name} with \"{}\"", shortened(argument))
    } else {
        tool_name.to_string()
    };
    format!(
        "{PERSON_DECLINED_START} {operation}. Do not do the same thing any other way, with a \
         different command, in a script or with another tool. Work that does not need it may go \
         on. If the rest of the task depends on it, say what is left undone and ask the user how \
         to go on."
    )
}

/// Does `text`, the text of a failed call, say that a person refused that call, or one
/// that a script made and did not catch?
///
/// The text must start with [`PERSON_DECLINED_START`], after what Biorouter itself puts
/// before it: the header of a failed result, and the name of the tool whose error ended a
/// script. A text that quotes the sentence further on says nothing. Neither does the
/// answer of `wait_for` when a person declined one of its checks, because it starts with
/// that tool's own words: the checklist check then works as after any other failed call.
pub(crate) fn says_a_person_declined(text: &str) -> bool {
    let text = super::tool_errors::without_tool_error_header(text);
    super::code_execution_extension::tool_error_that_ended_a_script(text)
        .unwrap_or(text)
        .starts_with(PERSON_DECLINED_START)
}

/// `text` on one line, cut to what a decline repeats.
fn shortened(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_DECLINED_OPERATION {
        return line;
    }
    let cut: String = line.chars().take(MAX_DECLINED_OPERATION).collect();
    format!("{cut}...")
}

/// #543: what the model is told when a call needs a person's approval and the
/// run has nobody to give it (a headless `biorouter run`, a scheduled run).
///
/// Not [`DECLINED_RESPONSE`]: nobody declined, and "explain the situation and
/// STOP" ended tasks that had other ways forward. It keeps the instruction not to
/// retry the same call, because every variant of it still needs approval and is
/// refused the same way. A Code Execution script's call is told the same
/// sentence (`script_call_gate`), so a direct call and a script call read alike.
pub const UNATTENDED_APPROVAL_RESPONSE: &str = "This tool call was not run: it needs a person's \
    approval, and nobody can be asked in this unattended run, so the run's policy does not \
    permit it. Nobody declined it, and the tool itself still works: continue the task another \
    way, with a call that does not need approval. Do not retry the same call.";

pub const CHAT_MODE_TOOL_SKIPPED_RESPONSE: &str = "Let the user know the tool call was skipped in biorouter chat mode. \
                                        DO NOT apologize for skipping the tool call. DO NOT say sorry. \
                                        Provide an explanation of what the tool call would do, structured as a \
                                        plan for the user. Again, DO NOT apologize. \
                                        **Example Plan:**\n \
                                        1. **Identify Task Scope** - Determine the purpose and expected outcome.\n \
                                        2. **Outline Steps** - Break down the steps.\n \
                                        If needed, adjust the explanation based on user preferences or questions.";

pub const EXPIRED_RESPONSE: &str = "The permission prompt for this tool call expired before the \
    user answered it, so the tool was NOT run. The user is likely away. Do not silently retry the \
    same call; summarize what you were about to do and stop.";

/// PAR-04: the result recorded for a tool that was still running when the user
/// cancelled the turn, so its slot in the batch is never left empty.
///
/// Cancellation breaks the batch execution loop immediately, abandoning any tool
/// that has not yet returned. Without this backfill the post-batch loop persists
/// those requests as `tool_use` blocks with no `tool_result`, and a transcript
/// carrying an unmatched `tool_use` is one every provider rejects on replay.
pub const CANCELLED_MID_RUN_RESPONSE: &str = "The user cancelled this turn while the tool call \
    was still running, so it was interrupted and produced no result. It may have partially \
    completed. Do not assume it succeeded, and do not silently retry it.";

pub const CANCELLED_RESPONSE: &str = "The user cancelled this turn before deciding on this tool \
    call, so the tool was NOT run.";

/// How long a tool-permission prompt stays answerable before it expires (BR-62).
///
/// Deliberately generous: the human on the other end may be reading the diff, in
/// another window, or at lunch, and a premature expiry is indistinguishable from
/// a denial they never made. The TTL exists to bound the *pathological* case —
/// a confirmation that can never arrive because the client crashed, navigated
/// away, or dropped the card — which before BR-62 parked the turn (and the
/// session's turn lock) forever.
const DEFAULT_CONFIRMATION_TIMEOUT_SECS: u64 = 3600;

/// Resolve the permission-prompt TTL, honoring `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` in the
/// environment or in `config.yaml`.
///
/// `pub(crate)` for [`crate::agents::script_call_gate`]: a card raised for a
/// call inside a Code Execution script is the same question as the card for a
/// direct call, so it stays answerable for exactly as long.
pub(crate) fn confirmation_timeout() -> Option<Duration> {
    parse_confirmation_timeout(
        crate::config::Config::global().get_param_text("BIOROUTER_CONFIRMATION_TIMEOUT_SECS"),
    )
}

/// What a denied tool call is answered with, chosen by which inspector denied it.
///
/// One function for both places a denial is written: the agent loop's own
/// denied calls (`Agent::handle_denied_tools`) and a denied call inside a Code
/// Execution script (`script_call_gate`). The two used to be one inline match,
/// and a second inline copy is how a refusal comes to read differently
/// depending on whether the model called a tool directly or from a script.
pub(crate) fn denied_response_text(
    request_id: &str,
    inspection_results: &[crate::tool_inspection::InspectionResult],
) -> String {
    use crate::tool_inspection::InspectionAction;

    // When an inspector denied this call, tell the model why so it can adjust
    // instead of blindly retrying. The always-on catastrophic-command block
    // (security inspector) and hook denials carry a reason; surface it verbatim
    // / with context.
    let deny_reason = inspection_results.iter().find(|result| {
        result.tool_request_id == request_id
            && result.action == InspectionAction::Deny
            && !result.reason.trim().is_empty()
    });
    match deny_reason {
        Some(result) if result.inspector_name == crate::hooks::inspector::HOOK_INSPECTOR_NAME => {
            format!("{DECLINED_RESPONSE}\n\nHook feedback: {}", result.reason)
        }
        // Non-bypassable safety block: the user did not decline, the command is
        // refused outright, so return the reason directly.
        Some(result) if result.inspector_name == "security" => result.reason.clone(),
        Some(result)
            if result.inspector_name
                == crate::permission::managed_inspector::MANAGED_INSPECTOR_NAME =>
        {
            result.reason.clone()
        }
        // BR-29/BR-31: a loop guard tripped — the call repeated itself, or the
        // tool has been failing the same way over and over. The user did not
        // decline anything; telling the model they did (the old
        // DECLINED_RESPONSE) is actively misleading and leaves it unable to
        // diagnose the stop. Return the real reason.
        Some(result) if result.inspector_name == crate::tool_monitor::REPETITION_INSPECTOR_NAME => {
            result.reason.clone()
        }
        // #63: a cross-session memory shape Biorouter refuses (the whole-store
        // global read). Same reasoning as the loop guards above — the user
        // declined nothing, and the reason is the only thing that tells the
        // model the itemised call still works. `DECLINED_RESPONSE` here would
        // name no way on, and would read as the feature being off.
        Some(result)
            if result.inspector_name
                == crate::security::global_memory::GLOBAL_MEMORY_INSPECTOR_NAME =>
        {
            result.reason.clone()
        }
        // The two stores refused by channel, not by tier: the transcript database and
        // the dictionary (DD-42). Nobody declined, and each reason names the door that
        // still works (`chatrecall`, the Dictionary page). Measured live on 2026-11-06:
        // GPT-5.5 asked to `cat` the dictionary was told "the user has declined" and
        // reported a refusal that never happened.
        Some(result)
            if result.inspector_name
                == crate::security::session_store::SESSION_STORE_INSPECTOR_NAME
                || result.inspector_name
                    == crate::security::dictionary_store::DICTIONARY_STORE_INSPECTOR_NAME =>
        {
            result.reason.clone()
        }
        // F4: a `workspace_set_tools` change that cannot be made — a built-in
        // capability named for removal, a knowledge base that does not exist —
        // refused BEFORE any card. Nobody was asked, and the reason is the handler's
        // own sentence.
        Some(result)
            if result.inspector_name
                == crate::agents::workspace_inspector::WORKSPACE_MUTATION_INSPECTOR_NAME =>
        {
            result.reason.clone()
        }
        // The planning gate: nobody declined, and the reason IS the instruction
        // — write the checklist, then repeat the call. `DECLINED_RESPONSE` here
        // would tell the model not to call the tool again, and would silently
        // remove the one behaviour the gate exists to deliver.
        Some(result)
            if result.inspector_name == crate::agents::planning_gate::PLANNING_GATE_NAME =>
        {
            result.reason.clone()
        }
        // #545: a bare tool name that matched no offered tool, or several. Nobody
        // declined it, and the reason names the offered tools it could mean.
        Some(result)
            if result.inspector_name
                == crate::agents::reply_parts::OFFERED_ROSTER_INSPECTOR_NAME =>
        {
            result.reason.clone()
        }
        _ => DECLINED_RESPONSE.to_string(),
    }
}

/// The TTL policy, split out from the env read so it can be tested without
/// mutating process-global state.
///
/// `0` disables the TTL and restores the pre-BR-62 behaviour of waiting forever
/// (still cancellable), for anyone who would rather block than risk an expiry.
/// Unset or unparseable falls back to the default.
fn parse_confirmation_timeout(raw: Option<String>) -> Option<Duration> {
    let secs = raw
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CONFIRMATION_TIMEOUT_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

/// How a wait for a tool-permission decision ended (BR-62).
enum ConfirmationWait {
    /// The user (or a client acting for them) decided.
    Confirmed(PermissionConfirmation),
    /// The TTL elapsed, or the prompt was dropped without a decision.
    Expired,
    /// The turn was cancelled out from under the prompt.
    Cancelled,
}

impl ConfirmationWait {
    fn ending(&self) -> CardEnding {
        match self {
            Self::Confirmed(answer) if answer.permission == Permission::Cancel => {
                CardEnding::Dismissed
            }
            Self::Confirmed(_) => CardEnding::Answered,
            Self::Expired => CardEnding::TimedOut,
            Self::Cancelled => CardEnding::Withdrawn,
        }
    }
}

struct PublishedPrompt {
    mirrored_in: Option<String>,
    ending: CardEnding,
}

/// The stream can be dropped at the card yield, or even while delegation
/// is still looking up the ancestors. All three registrations belong to this
/// one generation and must be retired without polling the stream again.
struct ConfirmationRegistration<'a> {
    agent: &'a Agent,
    ask: super::approval_relay::AskId,
    token: uuid::Uuid,
    cancellation: Option<&'a CancellationToken>,
    received: Option<Permission>,
    published: Option<PublishedPrompt>,
}

impl Drop for ConfirmationRegistration<'_> {
    fn drop(&mut self) {
        // Never hold the sender map across the session or relay locks.
        drop(
            self.agent
                .take_registered_confirmation(&self.ask.request_id, self.token),
        );
        self.agent.finish_session_approval_prompt(
            self.token,
            self.received == Some(Permission::AllowOnce),
        );
        super::approval_relay::retire_prompt(
            &self.ask,
            self.token,
            self.received.as_ref(),
            self.cancellation,
        );
        if let Some(prompt) = &self.published {
            let home = &self.ask.session_id;
            let mirror = prompt.mirrored_in.iter().filter(|id| *id != home);
            PendingUserActions::global().announce_card_end(
                &self.ask.request_id,
                std::iter::once(home).chain(mirror),
                prompt.ending,
            );
        }
    }
}

/// Wait for this prompt's decision, bounded on three sides.
///
/// Before BR-62 this was a bare `recv()` on a per-agent channel: the only way out
/// was a decision, so a cancel could not unblock it and a decision that never came
/// hung the turn forever. Now the decision races the turn's cancellation token and
/// a TTL, so every path out of the prompt is one the loop can handle.
async fn await_confirmation(
    rx: oneshot::Receiver<PermissionConfirmation>,
    cancellation_token: Option<CancellationToken>,
    timeout: Option<Duration>,
) -> ConfirmationWait {
    let cancelled = async move {
        match cancellation_token {
            Some(token) => token.cancelled_owned().await,
            // No token: this arm must never win the race.
            None => std::future::pending::<()>().await,
        }
    };
    let expired = async move {
        match timeout {
            Some(ttl) => tokio::time::sleep(ttl).await,
            // TTL disabled: this arm must never win the race.
            None => std::future::pending::<()>().await,
        }
    };

    tokio::select! {
        // A delivered decision wins the channel race. The caller checks
        // that this turn is still live before acting on it or allowing reuse.
        biased;
        decision = rx => match decision {
            Ok(confirmation) => ConfirmationWait::Confirmed(confirmation),
            // Our sender was dropped without a decision (the prompt was forgotten
            // out from under us). Treat it as an expiry rather than parking on a
            // channel nobody holds.
            Err(_) => ConfirmationWait::Expired,
        },
        () = cancelled => ConfirmationWait::Cancelled,
        () = expired => ConfirmationWait::Expired,
    }
}

/// Record `text` as the tool response for `request`, marked as an error.
///
/// Every tool request must end with a tool response — a request with none breaks
/// the *next* provider call — so declines, expiries and cancels all funnel here.
async fn write_tool_response(
    request: &ToolRequest,
    request_to_response_map: &HashMap<String, Arc<Mutex<Message>>>,
    text: &str,
) {
    if let Some(response_msg) = request_to_response_map.get(&request.id) {
        let mut response = response_msg.lock().await;
        *response = response.clone().with_tool_response_with_metadata(
            request.id.clone(),
            Ok(rmcp::model::CallToolResult {
                content: vec![Content::text(text)],
                structured_content: None,
                is_error: Some(true),
                meta: None,
            }),
            request.metadata.as_ref(),
        );
    }
}

impl Agent {
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(crate) fn handle_approval_tool_requests<'a>(
        &'a self,
        tool_requests: &'a [ToolRequest],
        tool_futures: Arc<Mutex<Vec<(String, ToolStream)>>>,
        request_to_response_map: &'a HashMap<String, Arc<Mutex<Message>>>,
        cancellation_token: Option<CancellationToken>,
        session: &'a Session,
        session_incarnation: Option<i64>,
        inspection_results: &'a [crate::tool_inspection::InspectionResult],
    ) -> BoxStream<'a, anyhow::Result<Message>> {
        try_stream! {
        for (idx, request) in tool_requests.iter().enumerate() {
            if let Ok(tool_call) = request.tool_call.clone() {
                // PermissionRequest hooks may resolve the approval without
                // prompting the user (allow -> dispatch, deny -> declined).
                let hook_decision = {
                    let tool_input = tool_call
                        .arguments
                        .clone()
                        .map(serde_json::Value::Object)
                        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
                    let aggregate = self
                        .hooks_manager
                        .permission_request(&session.id, &session.working_dir, &tool_call.name, &tool_input)
                        .await;
                    // BR-19: this gate used to read only `aggregate.decision`, so a
                    // PermissionRequest hook's `additionalContext` / `systemMessage`
                    // was computed and thrown away. Stage them for the turn's
                    // injection point (a message yielded from here never enters the
                    // conversation, only the event stream).
                    if !aggregate.additional_context.is_empty() || !aggregate.system_messages.is_empty() {
                        self.hooks_manager.stage_tool_hook(
                            &session.id,
                            crate::hooks::StagedToolHook {
                                event: crate::hooks::HookEvent::PermissionRequest,
                                tool_request_id: request.id.clone(),
                                tool_name: tool_call.name.to_string(),
                                // Rewrites are PreToolUse-only: by here the call is
                                // already recorded in the transcript.
                                updated_input: None,
                                additional_context: aggregate.additional_context.clone(),
                                system_messages: aggregate.system_messages.clone(),
                            },
                        );
                    }
                    aggregate.decision
                };

                // Some approvals are questions for the human, not policy an
                // automation may answer: a security finding, an Auto-mode
                // sensitive-file escalation, a managed-policy ask, or (issue #63)
                // a machine-wide memory disclosure. Those inspectors exist
                // *because* automated grants must not decide the call, and a hook
                // is an automated grant that runs after the escalation-only merge,
                // where the lattice can no longer defend the verdict.
                let requires_a_human =
                    crate::tool_inspection::approval_requires_a_human(&request.id, inspection_results);

                match hook_decision {
                    // A hook `allow` on a non-delegable approval is dropped, not
                    // honoured — the card below is shown as if no hook had run.
                    // (Its `additionalContext` / `systemMessage` were already
                    // staged above and still reach the turn.)
                    // A hook's reason is written about this call, so it is not logged.
                    Some(crate::hooks::HookDecision::Allow { .. }) if requires_a_human => {
                        tracing::warn!(
                            counter.biorouter.non_delegable_approval_hook_ignored = 1,
                            tool_name = %tool_call.name,
                            tool_request_id = %request.id,
                            "PermissionRequest hook tried to auto-approve a security-raised \
                             approval; asking the user instead"
                        );
                    }
                    Some(crate::hooks::HookDecision::Allow { .. }) => {
                        tracing::info!(
                            tool_name = %tool_call.name,
                            tool_request_id = %request.id,
                            "PermissionRequest hook auto-approved tool call"
                        );
                        let (req_id, tool_result) = self.dispatch_model_tool_call(tool_call.clone(), request.id.clone(), cancellation_token.clone(), session, true).await;
                        let mut futures = tool_futures.lock().await;
                        futures.push((req_id, match tool_result {
                            Ok(result) => tool_stream(
                                result.notification_stream.unwrap_or_else(|| Box::new(stream::empty())),
                                result.result,
                            ),
                            Err(e) => tool_stream(
                                Box::new(stream::empty()),
                                futures::future::ready(Err(e)),
                            ),
                        }));
                        continue;
                    }
                    Some(crate::hooks::HookDecision::Deny { reason }) => {
                        tracing::info!(
                            tool_name = %tool_call.name,
                            tool_request_id = %request.id,
                            "PermissionRequest hook denied tool call"
                        );
                        if let Some(response_msg) = request_to_response_map.get(&request.id) {
                            let mut response = response_msg.lock().await;
                            *response = response.clone().with_tool_response_with_metadata(
                                request.id.clone(),
                                Ok(rmcp::model::CallToolResult {
                                    content: vec![Content::text(format!(
                                        "{DECLINED_RESPONSE}\n\nHook feedback: {reason}"
                                    ))],
                                    structured_content: None,
                                    is_error: Some(true),
                                    meta: None,
                                }),
                                request.metadata.as_ref(),
                            );
                        }
                        yield Message::assistant()
                            .with_system_notification(
                                crate::conversation::message::SystemNotificationType::InlineMessage,
                                format!("Hook denied permission for {}: {}", tool_call.name, reason),
                            )
                            .user_only();
                        continue;
                    }
                    _ => {}
                }

                // What the card tells the user about *why* they are being asked.
                let security_message = crate::tool_inspection::approval_prompt_for_request(
                    &request.id,
                    inspection_results,
                );

                // BR-63: give the card enough to decide with. The BR-18 registry
                // already grades every tool it handed the model this turn, and
                // the preview turns the raw arguments into the thing the user
                // actually needs to see — the command, or the diff.
                let arguments = tool_call.arguments.clone().unwrap_or_default();
                let risk = self.tool_risks.risk_for(&tool_call.name);
                let preview = crate::conversation::tool_preview::ToolPreview::for_tool_call(
                    &tool_call.name,
                    &arguments,
                );
                // BR-62: register this prompt's own channel BEFORE the card is
                // yielded, so an instant answer cannot arrive before there is a
                // sender to route it to.
                // A provider can reuse its call ID. A stale card must never
                // identify a later prompt, even on the very first late POST.
                // Keep this ID independent of the proven session offer token.
                let card_id = uuid::Uuid::new_v4().to_string();
                let (confirmation_rx, confirmation_token) =
                    self.register_confirmation_channel(&card_id, &request.id, cancellation_token.clone());

                // BR-71 Task 36b: an agent-created session's approvals belong to
                // the agent that created it. This decides within the chain's own
                // authority where it can, and otherwise surfaces the ask to a
                // person — in which case the card below is one of its two
                // surfaces and carries the same card id.
                let mut registration = ConfirmationRegistration {
                    agent: self,
                    ask: crate::agents::approval_relay::AskId {
                        session_id: session.id.clone(),
                        request_id: card_id.clone(),
                    },
                    token: confirmation_token,
                    cancellation: cancellation_token.as_ref(),
                    received: None,
                    published: None,
                };
                let delegation = crate::agents::approval_relay::begin_delegated_approval_for_prompt(
                    self,
                    request,
                    session,
                    inspection_results,
                    &card_id,
                    Some(confirmation_token),
                )
                .await;

                // #543: nobody can answer a card in an unattended run (a headless
                // `biorouter run`, a scheduled run). Refuse now, in words that say
                // so, rather than park for the TTL or have the CLI answer
                // "declined" for a person who was never there. A hook `allow` on
                // an ask a hook may answer has already run the call above, and an
                // ancestor that decided within its own authority still decides
                // (`DecidedByAncestor`).
                if !matches!(
                    delegation,
                    crate::agents::approval_relay::Delegation::DecidedByAncestor(_)
                ) && crate::user_surface::no_human_surface()
                {
                    drop(registration);
                    tracing::info!(
                        tool_name = %tool_call.name,
                        request_id = %request.id,
                        "Tool call needs approval and nobody can be asked; not run"
                    );
                    write_tool_response(request, request_to_response_map, UNATTENDED_APPROVAL_RESPONSE)
                        .await;
                    yield Message::assistant()
                        .with_system_notification(
                            crate::conversation::message::SystemNotificationType::InlineMessage,
                            format!(
                                "{} needs a person's approval, and nobody can be asked in this \
                                 run, so it was not run.",
                                tool_call.name
                            ),
                        )
                        .user_only();
                    continue;
                }

                let session_approval = if !requires_a_human
                    && security_message.is_none()
                    && risk == crate::permission::tool_risk::ToolRisk::Low
                    && matches!(delegation, crate::agents::approval_relay::Delegation::NotDelegated)
                {
                    match SkillSearch::ordinary_prompt(&tool_call.name, &arguments, &request.id, inspection_results) {
                        Some(search) => self.prepare_session_approval(
                            session,
                            session_incarnation,
                            &card_id,
                            confirmation_token,
                            search,
                            cancellation_token.as_ref(),
                        ).await,
                        None => SessionApproval::Ineligible,
                    }
                } else {
                    SessionApproval::Ineligible
                };
                // A retry of one pinned install the person allowed for this chat.
                // Only this ordinary card is skipped here, for this request alone:
                // its admission rides this request's dispatch below, and the
                // extension checks the whole binding and the archive's bytes, and
                // asks again on any change.
                let install_admission = match session_approval {
                    SessionApproval::Ineligible
                        if !requires_a_human
                            && security_message.is_none()
                            && matches!(delegation, crate::agents::approval_relay::Delegation::NotDelegated) =>
                    {
                        match InstallRetryCall::ordinary_prompt(&tool_call.name, &arguments, &request.id, inspection_results) {
                            Some(call) => self.reuse_install_retry_approval(
                                session,
                                session_incarnation,
                                &call,
                                &request.id,
                                cancellation_token.as_ref(),
                            ).await,
                            None => None,
                        }
                    }
                    _ => None,
                };
                let session_approval = match install_admission {
                    Some(_) => SessionApproval::Reused,
                    None => session_approval,
                };

                // No hook decision: notify hooks that a permission prompt is
                // being shown, then fall through to the normal confirmation.
                // Where nobody can be asked (#543) no prompt is shown.
                if !matches!(session_approval, SessionApproval::Reused)
                    && !crate::user_surface::no_human_surface()
                {
                    let mut payload = crate::hooks::HookPayload::new(
                        crate::hooks::HookEvent::Notification,
                        &session.id,
                        session.working_dir.to_string_lossy(),
                    );
                    payload.message = Some(format!("Permission required for {}", tool_call.name));
                    self.hooks_manager.fire(
                        crate::hooks::HookEvent::Notification,
                        Some("permission_prompt".to_string()),
                        payload,
                        session.working_dir.clone(),
                    );
                }

                // A card for an ask an ancestor already answered would flash and
                // vanish. `deliver` has already sent the decision into
                // `confirmation_rx`, so the wait below returns immediately.
                if !matches!(
                    delegation,
                    crate::agents::approval_relay::Delegation::DecidedByAncestor(_)
                ) && !matches!(session_approval, SessionApproval::Reused) {
                    let mut confirmation = Message::assistant()
                        .with_action_required_with_context(
                            card_id.clone(),
                            tool_call.name.to_string().clone(),
                            arguments,
                            security_message,
                            Some(risk),
                            preview,
                        )
                        .user_only();
                    if let SessionApproval::Offer(token) = &session_approval {
                        if let Some(MessageContent::ActionRequired(ActionRequired {
                            data: ActionRequiredData::ToolConfirmation { session_approval_token, .. },
                        })) = confirmation.content.last_mut()
                        {
                            *session_approval_token = Some(token.to_string());
                        }
                    }
                    // A-4, surface TWO. The chat where the escalation landed
                    // sees the SAME card value, carrying the SAME card id —
                    // which is what lets `approval_relay::lookup_route` route a
                    // decision posted from there back to this parked prompt.
                    //
                    // PUBLISHED, never persisted: it is another conversation's
                    // ask, and writing it into that session's history would put
                    // a foreign tool call in someone else's transcript
                    // permanently. `session_events::publish` is the ephemeral
                    // path and creates no ring of its own — a session nobody is
                    // observing simply drops it, and the card still shows in the
                    // origin's own tab.
                    //
                    // This does NOT touch reconciliation #23's ordering
                    // invariant: that is about the ORIGIN session's stream, and
                    // this publishes to a different session's bus.
                    let mirrored_in = if let crate::agents::approval_relay::Delegation::AwaitingHuman {
                        surfaced_in,
                    } = &delegation
                    {
                        crate::session_events::publish(
                            surfaced_in,
                            crate::session_events::SessionBusEvent::Agent(
                                crate::agents::AgentEvent::Message(confirmation.clone()),
                            ),
                        );
                        Some(surfaced_in.clone())
                    } else {
                        None
                    };
                    // Arm immediately before yielding. A stopped stream may never
                    // resume, and an automatic decision never drew a card.
                    registration.published = Some(PublishedPrompt {
                        mirrored_in,
                        ending: CardEnding::Withdrawn,
                    });
                    yield confirmation;
                }

                // The wait is now bounded on three sides: the decision itself, a
                // cancel of the turn (so a programmatic `/agent/cancel` unblocks
                // it — before BR-62 only tearing the SSE socket down did), and a
                // TTL (so a decision that never arrives cannot park the turn
                // forever).
                let wait = if matches!(session_approval, SessionApproval::Reused) {
                    ConfirmationWait::Confirmed(PermissionConfirmation {
                        principal_type: crate::permission::permission_confirmation::PrincipalType::Tool,
                        permission: Permission::AllowOnce,
                    })
                } else {
                    await_confirmation(
                        confirmation_rx,
                        cancellation_token.clone(),
                        confirmation_timeout(),
                    )
                    .await
                };
                let wait = if cancellation_token.as_ref().is_some_and(CancellationToken::is_cancelled) {
                    ConfirmationWait::Cancelled
                } else {
                    wait
                };
                if let ConfirmationWait::Confirmed(answer) = &wait {
                    registration.received = Some(answer.permission.clone());
                }
                if let Some(prompt) = &mut registration.published {
                    prompt.ending = wait.ending();
                }
                drop(registration);
                let confirmation = match wait {
                    ConfirmationWait::Confirmed(confirmation) => confirmation,
                    ConfirmationWait::Expired => {
                        tracing::warn!(
                            tool_name = %tool_call.name,
                            request_id = %request.id,
                            "Tool permission prompt expired without a decision"
                        );
                        write_tool_response(request, request_to_response_map, EXPIRED_RESPONSE).await;
                        // The card's buttons go with its window: the notice
                        // names the card, so every surface that drew it shows
                        // it expired instead of offering a decision nothing
                        // waits on. Yielded like the card, and like the card
                        // never stored; the escalated copy (surface two) hears
                        // it on the bus it was published to.
                        let notice = crate::pending_user_action::card_expiry_notice(
                            &card_id,
                            &format!("The permission prompt for {}", tool_call.name),
                        );
                        if let crate::agents::approval_relay::Delegation::AwaitingHuman {
                            surfaced_in,
                        } = &delegation
                        {
                            crate::session_events::publish(
                                surfaced_in,
                                crate::session_events::SessionBusEvent::Agent(
                                    crate::agents::AgentEvent::Message(notice.clone()),
                                ),
                            );
                        }
                        yield notice;
                        continue;
                    }
                    ConfirmationWait::Cancelled => {
                        tracing::info!(
                            tool_name = %tool_call.name,
                            request_id = %request.id,
                            "Turn cancelled while awaiting tool permission"
                        );
                        // Answer this prompt *and* every prompt we would have
                        // shown after it, so the cancelled turn still leaves a
                        // well-formed conversation (a tool request with no
                        // response breaks the next provider call).
                        for pending in &tool_requests[idx..] {
                            write_tool_response(pending, request_to_response_map, CANCELLED_RESPONSE).await;
                        }
                        break;
                    }
                };

                // Log user decision if this was a security-inspector finding
                if let Some(finding_id) = get_security_finding_id_from_results(&request.id, inspection_results) {
                    tracing::info!(
                        counter.biorouter.security_finding_user_decisions = 1,
                        decision = ?confirmation.permission,
                        finding_id = %finding_id,
                        "User security decision"
                    );
                }

                if confirmation.permission == Permission::AllowOnce || confirmation.permission == Permission::AlwaysAllow {
                    // An install admission is carried on this dispatch's own result
                    // the moment it returns, and on nothing else: a refused dispatch
                    // drops it, and the result ends it.
                    let dispatch = self.dispatch_model_tool_call(tool_call.clone(), request.id.clone(), cancellation_token.clone(), session, true);
                    let (req_id, tool_result) = if matches!(session_approval, SessionApproval::Ineligible) {
                        dispatch.await
                    } else {
                        SESSION_APPROVAL_DISPATCH
                            .scope(SessionApprovedTool::of(&tool_call.name), dispatch)
                            .await
                    };
                    let tool_result = match install_admission {
                        Some(admission) => admission.carry(tool_result),
                        None => tool_result,
                    };
                    let mut futures = tool_futures.lock().await;

                    futures.push((req_id, match tool_result {
                        Ok(result) => tool_stream(
                            result.notification_stream.unwrap_or_else(|| Box::new(stream::empty())),
                            result.result,
                        ),
                        Err(e) => tool_stream(
                            Box::new(stream::empty()),
                            futures::future::ready(Err(e)),
                        ),
                    }));

                    // Update the shared permission manager when user selects "Always Allow"
                    if confirmation.permission == Permission::AlwaysAllow {
                        self.tool_inspection_manager
                            .update_permission_manager(&tool_call.name, PermissionLevel::AlwaysAllow)
                            .await;
                    }
                } else {
                    // Declined - update the specific response message for this request
                    let by_a_person = confirmation.permission.is_a_persons_no()
                        && !matches!(
                            delegation,
                            crate::agents::approval_relay::Delegation::DecidedByAncestor(_)
                        );
                    let declined = if by_a_person {
                        person_declined_response(
                            &tool_call.name,
                            tool_call.arguments.as_ref(),
                            &request.id,
                            inspection_results,
                        )
                    } else {
                        DECLINED_RESPONSE.to_string()
                    };
                    write_tool_response(request, request_to_response_map, &declined).await;

                    if confirmation.permission == Permission::AlwaysDeny {
                        self.tool_inspection_manager
                            .update_permission_manager(&tool_call.name, PermissionLevel::NeverAllow)
                            .await;
                    }
                }
            }
        }
    }.boxed()
    }

    pub(crate) fn handle_frontend_tool_request<'a>(
        &'a self,
        tool_request: &'a ToolRequest,
        message_tool_response: Arc<Mutex<Message>>,
    ) -> BoxStream<'a, anyhow::Result<Message>> {
        try_stream! {
                if let Ok(tool_call) = tool_request.tool_call.clone() {
                    if self.is_frontend_tool(&tool_call.name).await {
                        // Send frontend tool request and wait for response
                        yield Message::assistant().with_frontend_tool_request(
                            tool_request.id.clone(),
                            Ok(tool_call.clone())
                        );

                        if let Some((id, result)) = self.tool_result_rx.lock().await.recv().await {
                            let mut response = message_tool_response.lock().await;
                            *response = response.clone().with_tool_response_with_metadata(
                                id,
                                result,
                                tool_request.metadata.as_ref(),
                            );
                        }
                    }
            }
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::permission_confirmation::PrincipalType;

    fn allow_once() -> PermissionConfirmation {
        PermissionConfirmation {
            principal_type: PrincipalType::Tool,
            permission: Permission::AllowOnce,
        }
    }

    /// The two stores refused by channel reach the model in their own words, never as
    /// "the user has declined", which is false and names no door that works. Found live
    /// on 2026-11-06: GPT-5.5 asked to `cat` the dictionary store was told the user had
    /// declined.
    #[test]
    fn a_store_refusal_reaches_the_model_in_its_own_words() {
        use crate::tool_inspection::{InspectionAction, InspectionResult};
        for inspector in [
            crate::security::session_store::SESSION_STORE_INSPECTOR_NAME,
            crate::security::dictionary_store::DICTIONARY_STORE_INSPECTOR_NAME,
        ] {
            let reason = format!("Refused by {inspector}: use the door that works.");
            let results = vec![InspectionResult {
                tool_request_id: "r1".into(),
                action: InspectionAction::Deny,
                reason: reason.clone(),
                confidence: 1.0,
                inspector_name: inspector.to_string(),
                finding_id: None,
            }];
            assert_eq!(denied_response_text("r1", &results), reason);
        }
    }

    #[test]
    fn timeout_defaults_when_unset_or_garbage() {
        assert_eq!(
            parse_confirmation_timeout(None),
            Some(Duration::from_secs(DEFAULT_CONFIRMATION_TIMEOUT_SECS))
        );
        assert_eq!(
            parse_confirmation_timeout(Some("not-a-number".into())),
            Some(Duration::from_secs(DEFAULT_CONFIRMATION_TIMEOUT_SECS))
        );
    }

    #[test]
    fn timeout_is_configurable_and_zero_disables_it() {
        assert_eq!(
            parse_confirmation_timeout(Some("90".into())),
            Some(Duration::from_secs(90))
        );
        // 0 opts back into the pre-BR-62 "wait forever" behaviour.
        assert_eq!(parse_confirmation_timeout(Some("0".into())), None);
    }

    #[tokio::test]
    async fn a_decision_resolves_the_wait() {
        let (tx, rx) = oneshot::channel();
        tx.send(allow_once()).unwrap();

        let wait = await_confirmation(rx, Some(CancellationToken::new()), None).await;

        assert!(matches!(
            wait,
            ConfirmationWait::Confirmed(c) if c.permission == Permission::AllowOnce
        ));
    }

    #[test]
    fn a_prompt_end_never_discloses_the_decision() {
        for permission in [
            Permission::AllowOnce,
            Permission::AlwaysAllow,
            Permission::DenyOnce,
            Permission::AlwaysDeny,
            Permission::DenyUnanswered,
        ] {
            let mut decision = allow_once();
            decision.permission = permission;
            assert_eq!(
                ConfirmationWait::Confirmed(decision).ending(),
                CardEnding::Answered
            );
        }
        let mut cancel = allow_once();
        cancel.permission = Permission::Cancel;
        assert_eq!(
            ConfirmationWait::Confirmed(cancel).ending(),
            CardEnding::Dismissed
        );
    }

    /// The BR-62 headline: a cancel now unblocks a prompt the turn is parked on.
    /// Before, the only way out of the wait was a decision, so a programmatic
    /// cancel left the turn (and its session turn lock) hung forever.
    #[tokio::test]
    async fn cancellation_unblocks_the_wait() {
        let (_tx, rx) = oneshot::channel();
        let token = CancellationToken::new();
        token.cancel();

        let wait = await_confirmation(rx, Some(token), None).await;

        assert_eq!(wait.ending(), CardEnding::Withdrawn);
        assert!(matches!(wait, ConfirmationWait::Cancelled));
    }

    #[tokio::test]
    async fn ttl_expires_the_wait() {
        // Sender held alive, so only the TTL can end this wait.
        let (_tx, rx) = oneshot::channel();

        let wait = await_confirmation(
            rx,
            Some(CancellationToken::new()),
            Some(Duration::from_millis(10)),
        )
        .await;

        assert_eq!(wait.ending(), CardEnding::TimedOut);
        assert!(matches!(wait, ConfirmationWait::Expired));
    }

    /// A prompt dropped without a decision must not park the loop on a channel
    /// nobody holds.
    #[tokio::test]
    async fn a_dropped_prompt_expires_the_wait() {
        let (tx, rx) = oneshot::channel::<PermissionConfirmation>();
        drop(tx);

        let wait = await_confirmation(rx, Some(CancellationToken::new()), None).await;

        assert!(matches!(wait, ConfirmationWait::Expired));
    }

    /// A decision that landed is honored even if the turn is cancelled in the
    /// same instant — the user did answer, and the `biased` select respects that.
    #[tokio::test]
    async fn a_landed_decision_beats_a_simultaneous_cancel() {
        let (tx, rx) = oneshot::channel();
        tx.send(allow_once()).unwrap();
        let token = CancellationToken::new();
        token.cancel();

        let wait = await_confirmation(rx, Some(token), Some(Duration::from_millis(0))).await;

        assert!(matches!(wait, ConfirmationWait::Confirmed(_)));
    }

    /// With no cancellation token and no TTL the wait must still be driven purely
    /// by the decision — neither dummy arm may fire.
    #[tokio::test]
    async fn no_token_and_no_ttl_waits_for_the_decision() {
        let (tx, rx) = oneshot::channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = tx.send(allow_once());
        });

        let wait = await_confirmation(rx, None, None).await;

        assert!(matches!(wait, ConfirmationWait::Confirmed(_)));
    }
}

#[cfg(test)]
mod issue543_approval_tests {
    use super::*;
    #[cfg(unix)]
    use crate::agents::agent::ToolStreamItem;
    use crate::agents::agent::{AgentConfig, ConfirmationOutcome};
    use crate::agents::extension::ExtensionConfig;
    use crate::config::{BioRouterMode, PermissionManager};
    use crate::conversation::message::MessageContent;
    #[cfg(unix)]
    use crate::hooks::{HookDefinition, HookEvent, HookMatcherGroup};
    use crate::hooks::{HooksConfig, HooksManager};
    use crate::permission::permission_confirmation::PrincipalType;
    use crate::session::session_manager::SessionType;
    use crate::session::SessionManager;
    #[cfg(unix)]
    use crate::tool_inspection::InspectionAction;
    use crate::tool_inspection::InspectionResult;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TOOL: &str = "issue543probe__probe";

    struct ProbeClient(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl crate::agents::mcp_client::McpClientTrait for ProbeClient {
        async fn list_tools(
            &self,
            _cursor: Option<String>,
            _cancel: CancellationToken,
        ) -> Result<rmcp::model::ListToolsResult, rmcp::ServiceError> {
            Ok(rmcp::model::ListToolsResult {
                tools: vec![rmcp::model::Tool::new(
                    "probe",
                    "inert counted probe",
                    serde_json::Map::new(),
                )],
                next_cursor: None,
                meta: None,
            })
        }

        async fn call_tool(
            &self,
            name: &str,
            _arguments: Option<rmcp::model::JsonObject>,
            _meta: crate::agents::mcp_client::McpMeta,
            _cancel: CancellationToken,
        ) -> Result<rmcp::model::CallToolResult, rmcp::ServiceError> {
            assert_eq!(name, "probe");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(rmcp::model::CallToolResult {
                content: vec![Content::text("ISSUE543_PROBE_RAN")],
                structured_content: None,
                is_error: Some(false),
                meta: None,
            })
        }

        fn get_info(&self) -> Option<&rmcp::model::InitializeResult> {
            None
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        agent: Agent,
        session: Session,
        calls: Arc<AtomicUsize>,
        parent: Option<String>,
    }

    async fn fixture(delegated: bool, hooks: HooksConfig) -> Fixture {
        let dir = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new(dir.path().join("sessions")));
        let permissions = Arc::new(PermissionManager::new(dir.path().join("permissions")));
        let mut agent = Agent::with_config(
            AgentConfig::new(
                Arc::clone(&sessions),
                permissions,
                None,
                BioRouterMode::Approve,
            )
            .with_project_hooks(false),
        );
        agent.hooks_manager = Arc::new(HooksManager::with_config(
            hooks,
            false,
            Arc::clone(&agent.provider),
        ));
        agent
            .extension_manager
            .set_working_dir(dir.path().to_path_buf())
            .await;
        let calls = Arc::new(AtomicUsize::new(0));
        let config = ExtensionConfig::stdio(
            "issue543probe",
            "unused-fixture-command",
            "inert probe",
            30_u64,
        );
        agent
            .extension_manager
            .add_client(
                config.key(),
                config,
                Arc::new(ProbeClient(Arc::clone(&calls))),
                None,
                None,
            )
            .await;
        let mut session = sessions
            .create_session(
                dir.path().to_path_buf(),
                "issue543".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let parent =
            delegated.then(|| format!("issue543-absent-ancestor-{}", uuid::Uuid::new_v4()));
        session.parent_session_id = parent.clone();
        Fixture {
            _dir: dir,
            agent,
            session,
            calls,
            parent,
        }
    }

    fn request() -> ToolRequest {
        ToolRequest {
            id: format!("issue543-{}", uuid::Uuid::new_v4()),
            tool_call: Ok(rmcp::model::CallToolRequestParams {
                task: None,
                meta: None,
                name: TOOL.into(),
                arguments: Some(rmcp::object!({})),
            }),
            metadata: None,
            tool_meta: None,
        }
    }

    #[cfg(unix)]
    fn human_only(request: &ToolRequest) -> Vec<InspectionResult> {
        vec![InspectionResult {
            tool_request_id: request.id.clone(),
            action: InspectionAction::RequireApproval(Some("synthetic managed ask".into())),
            reason: "synthetic managed ask".into(),
            confidence: 1.0,
            inspector_name: crate::permission::managed_inspector::MANAGED_INSPECTOR_NAME.into(),
            finding_id: Some("ISSUE543-HUMAN".into()),
        }]
    }

    #[cfg(unix)]
    fn allow_hook() -> HooksConfig {
        let mut hooks = HooksConfig::default();
        hooks.events.insert(
            HookEvent::PermissionRequest,
            vec![HookMatcherGroup {
                matcher: Some(TOOL.into()),
                input_matcher: None,
                hooks: vec![HookDefinition::Command {
                    command:
                        r#"printf '%s\n' '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#
                            .into(),
                    timeout: Some(2),
                }],
            }],
        );
        hooks
    }

    async fn drain(
        f: &Fixture,
        request: &ToolRequest,
        results: &[InspectionResult],
        response: Arc<Mutex<Message>>,
        futures: Arc<Mutex<Vec<(String, ToolStream)>>>,
        answer: Option<Permission>,
    ) -> Vec<Message> {
        let requests = [request.clone()];
        let responses = HashMap::from([(request.id.clone(), response)]);
        let cancel = CancellationToken::new();
        let mut stream = f.agent.handle_approval_tool_requests(
            &requests,
            futures,
            &responses,
            Some(cancel.clone()),
            &f.session,
            None,
            results,
        );
        let mut observed = Vec::new();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(5), stream.next()).await;
            let next = match next {
                Ok(next) => next,
                Err(_) => {
                    cancel.cancel();
                    panic!("approval stream parked instead of finishing or surfacing its card");
                }
            };
            let Some(message) = next else { break };
            let message = message.unwrap();
            if let Some(card_id) = crate::pending_user_action::ephemeral_card_id(&message) {
                if let Some(permission) = answer.clone() {
                    assert_eq!(
                        f.agent
                            .handle_confirmation(
                                card_id.to_owned(),
                                PermissionConfirmation {
                                    principal_type: PrincipalType::Tool,
                                    permission,
                                }
                            )
                            .await,
                        ConfirmationOutcome::Delivered
                    );
                } else {
                    // Finish the current implementation's unwanted card without a TTL wait.
                    cancel.cancel();
                }
            }
            observed.push(message);
        }
        observed
    }

    fn card_count(messages: &[Message]) -> usize {
        messages
            .iter()
            .flat_map(|message| &message.content)
            .filter(|content| matches!(content, MessageContent::ActionRequired(_)))
            .count()
    }

    async fn assert_retired(f: &Fixture, messages: &[Message]) {
        assert!(f.agent.pending_confirmations.lock().unwrap().is_empty());
        if let Some(parent) = &f.parent {
            assert!(!crate::agents::approval_relay::has_pending_in_tree(parent));
        }
        assert_eq!(
            f.agent.config.permission_manager.get_user_permission(TOOL),
            None
        );
        let Some(card_id) = messages
            .iter()
            .find_map(crate::pending_user_action::ephemeral_card_id)
        else {
            return;
        };
        assert!(!f.agent.has_pending_confirmation(card_id));
        assert!(crate::agents::approval_relay::lookup(card_id, &f.session.id).is_none());
        if let Some(parent) = &f.parent {
            assert!(crate::agents::approval_relay::lookup(card_id, parent).is_none());
        }
        assert_eq!(
            f.agent
                .handle_confirmation(
                    card_id.to_owned(),
                    PermissionConfirmation {
                        principal_type: PrincipalType::Tool,
                        permission: Permission::AllowOnce,
                    }
                )
                .await,
            ConfirmationOutcome::Unknown,
            "a stale allow must not revive a refused call"
        );
    }

    async fn shown_card(stream: &mut BoxStream<'_, anyhow::Result<Message>>) -> String {
        let message = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        crate::pending_user_action::ephemeral_card_id(&message)
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn a_late_first_click_cannot_answer_a_reused_provider_call_id() {
        use crate::agents::approval_relay as relay;
        use crate::pending_user_action::DecisionAuthority;

        for delegated in [false, true] {
            let f = fixture(delegated, HooksConfig::default()).await;
            let request = request();
            let response = Arc::new(Mutex::new(Message::user()));
            let responses = HashMap::from([(request.id.clone(), Arc::clone(&response))]);
            let queued = Arc::new(Mutex::new(Vec::new()));
            let park = || {
                f.agent.handle_approval_tool_requests(
                    std::slice::from_ref(&request),
                    Arc::clone(&queued),
                    &responses,
                    Some(CancellationToken::new()),
                    &f.session,
                    None,
                    &[],
                )
            };
            let mut first = park();
            let expired = shown_card(&mut first).await;
            drop(first);
            let mut successor = park();
            let live = shown_card(&mut successor).await;

            // The first attempt to answer the old card starts only now.
            for surface in std::iter::once(&f.session.id).chain(f.parent.iter()) {
                for id in [&expired, &request.id] {
                    assert!(relay::lookup_route(id, surface).is_none());
                    assert_eq!(
                        f.agent
                            .handle_confirmation_for_session(
                                surface,
                                id.clone(),
                                PermissionConfirmation {
                                    principal_type: PrincipalType::Tool,
                                    permission: Permission::AllowOnce,
                                },
                                DecisionAuthority::for_test_proven(),
                            )
                            .await,
                        ConfirmationOutcome::Unknown
                    );
                    assert!(f.agent.has_pending_confirmation(&live));
                    assert_eq!(relay::lookup_route(&live, surface).is_some(), delegated);
                }
            }
            assert_eq!(f.agent.confirmation_tool_request_id(&expired), None);
            assert_eq!(
                f.agent.confirmation_tool_request_id(&live),
                Some(request.id.clone())
            );
            assert_eq!(
                f.agent
                    .handle_confirmation_for_session(
                        &f.session.id,
                        live,
                        PermissionConfirmation {
                            principal_type: PrincipalType::Tool,
                            permission: Permission::DenyOnce,
                        },
                        DecisionAuthority::for_test_proven(),
                    )
                    .await,
                ConfirmationOutcome::Delivered
            );
            assert!(
                tokio::time::timeout(Duration::from_secs(5), successor.next())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(queued.lock().await.is_empty());
            let response = response.lock().await;
            let reply = response
                .content
                .iter()
                .find_map(MessageContent::as_tool_response)
                .unwrap();
            assert_eq!(reply.id, request.id);
            assert_eq!(reply.tool_result.as_ref().unwrap().is_error, Some(true));
        }
    }

    #[tokio::test]
    async fn delegated_approval_is_bound_to_the_waiter_that_consumes_it() {
        use crate::agents::approval_relay::{self as relay, AskKey, ResolveOutcome};
        use crate::pending_user_action::DecisionAuthority;

        let f = fixture(true, HooksConfig::default()).await;
        let request = request();
        let parent = f.parent.as_deref().unwrap();
        let key = AskKey::for_request(&request).unwrap();
        let remembered =
            || relay::remembered(parent, &f.session.working_dir.to_string_lossy(), &key);
        let responses =
            HashMap::from([(request.id.clone(), Arc::new(Mutex::new(Message::user())))]);
        let park = |cancel| {
            f.agent.handle_approval_tool_requests(
                std::slice::from_ref(&request),
                Arc::new(Mutex::new(Vec::new())),
                &responses,
                Some(cancel),
                &f.session,
                None,
                &[],
            )
        };
        let allow = || PermissionConfirmation {
            principal_type: PrincipalType::Tool,
            permission: Permission::AllowOnce,
        };
        let authority = DecisionAuthority::for_test_proven();
        let mut original = park(CancellationToken::new());
        let old_id = shown_card(&mut original).await;
        let stale = relay::lookup_route(&old_id, parent).unwrap();
        assert!(matches!(
            stale.resolve(Permission::AllowOnce, parent),
            ResolveOutcome::Resolved { .. }
        ));
        assert_eq!(remembered(), None);

        // Replace the same provider ID before the first stream is dropped.
        let mut current = park(CancellationToken::new());
        let current_id = shown_card(&mut current).await;
        assert_ne!(old_id, current_id);
        drop(original);
        assert_eq!(
            stale.resolve(Permission::DenyOnce, parent),
            ResolveOutcome::Unknown
        );
        assert_eq!(
            stale.deliver(&f.agent, allow(), authority).await,
            ConfirmationOutcome::Unknown
        );
        assert!(f.agent.has_pending_confirmation(&current_id));
        let route = relay::lookup_route(&current_id, parent).unwrap();
        assert!(matches!(
            route.resolve(Permission::AllowOnce, parent),
            ResolveOutcome::Resolved { .. }
        ));
        assert_eq!(
            route.deliver(&f.agent, allow(), authority).await,
            ConfirmationOutcome::Delivered
        );
        assert_eq!(remembered(), None);
        drop(current);
        assert_eq!(remembered(), None);

        for stopped in [true, false] {
            let cancel = CancellationToken::new();
            let mut stream = park(cancel.clone());
            let id = shown_card(&mut stream).await;
            let route = relay::lookup_route(&id, parent).unwrap();
            assert!(matches!(
                route.resolve(Permission::AllowOnce, parent),
                ResolveOutcome::Resolved { .. }
            ));
            assert_eq!(
                route.deliver(&f.agent, allow(), authority).await,
                ConfirmationOutcome::Delivered
            );
            assert_eq!(
                route.resolve(Permission::DenyOnce, parent),
                ResolveOutcome::AlreadyResolved(Permission::AllowOnce)
            );
            assert_eq!(remembered(), None);
            if stopped {
                cancel.cancel();
            }
            assert!(tokio::time::timeout(Duration::from_secs(5), stream.next())
                .await
                .unwrap()
                .is_none());
            assert_eq!(remembered(), (!stopped).then_some(Permission::AllowOnce));
        }
    }

    async fn assert_unattended_refusal(
        f: &Fixture,
        request: &ToolRequest,
        results: &[InspectionResult],
    ) {
        let response = Arc::new(Mutex::new(Message::user()));
        let futures = Arc::new(Mutex::new(Vec::new()));
        let observed = crate::user_surface::without_human_surface(drain(
            f,
            request,
            results,
            Arc::clone(&response),
            Arc::clone(&futures),
            None,
        ))
        .await;
        assert!(
            futures.lock().await.is_empty(),
            "an unattended refusal must not queue dispatch"
        );
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        assert_retired(f, &observed).await;
        assert_eq!(
            card_count(&observed),
            0,
            "nobody can answer an unattended card"
        );
        assert!(observed.iter().all(|message| !message.is_agent_visible()));
        let response = response.lock().await;
        let replies: Vec<_> = response
            .content
            .iter()
            .filter_map(MessageContent::as_tool_response)
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].id, request.id);
        let result = replies[0].tool_result.as_ref().unwrap();
        assert_eq!(result.is_error, Some(true));
        let text = response
            .content
            .iter()
            .filter_map(MessageContent::as_tool_response_text)
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        assert!(text.contains("not run"), "{text}");
        assert!(
            ["nobody", "unattended", "no human", "no person"]
                .iter()
                .any(|word| text.contains(word)),
            "{text}"
        );
        assert!(
            !text.contains("user has declined") && !text.contains("user declined"),
            "{text}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn issue543_unattended_root_refuses_without_a_card() {
        let f = fixture(false, HooksConfig::default()).await;
        assert_unattended_refusal(&f, &request(), &[]).await;
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn issue543_unattended_exhausted_delegate_refuses_without_a_card() {
        let f = fixture(true, HooksConfig::default()).await;
        assert_unattended_refusal(&f, &request(), &[]).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial_test::serial]
    async fn issue543_unattended_human_only_ask_cannot_be_allowed_by_a_hook() {
        let f = fixture(false, allow_hook()).await;
        let request = request();
        assert_unattended_refusal(&f, &request, &human_only(&request)).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial_test::serial]
    async fn issue543_person_surface_preserves_human_only_hook_restriction() {
        let f = fixture(false, allow_hook()).await;
        let request = request();
        let response = Arc::new(Mutex::new(Message::user()));
        let futures = Arc::new(Mutex::new(Vec::new()));
        let observed = drain(
            &f,
            &request,
            &human_only(&request),
            Arc::clone(&response),
            Arc::clone(&futures),
            Some(Permission::DenyOnce),
        )
        .await;
        assert_eq!(
            card_count(&observed),
            1,
            "a hook cannot answer the managed ask"
        );
        assert!(futures.lock().await.is_empty());
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        assert_retired(&f, &observed).await;
        let text = response
            .lock()
            .await
            .content
            .iter()
            .filter_map(MessageContent::as_tool_response_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.starts_with("The user has declined to run this tool."),
            "{text}"
        );
    }

    /// What the model is told when a person refuses a call the inspectors judged
    /// with `results`.
    async fn declined_text(results: impl Fn(&ToolRequest) -> Vec<InspectionResult>) -> String {
        answered_text(results, Permission::DenyOnce).await
    }

    /// What the model is told when the card ends with `answer`.
    async fn answered_text(
        results: impl Fn(&ToolRequest) -> Vec<InspectionResult>,
        answer: Permission,
    ) -> String {
        let f = fixture(false, HooksConfig::default()).await;
        let (text, cards) = refused_text(&f, results, answer).await;
        assert_eq!(cards, 1);
        text
    }

    /// The text of a refused call, and how many cards it showed.
    async fn refused_text(
        f: &Fixture,
        results: impl Fn(&ToolRequest) -> Vec<InspectionResult>,
        answer: Permission,
    ) -> (String, usize) {
        let request = request();
        let response = Arc::new(Mutex::new(Message::user()));
        let futures = Arc::new(Mutex::new(Vec::new()));
        let observed = drain(
            f,
            &request,
            &results(&request),
            Arc::clone(&response),
            Arc::clone(&futures),
            Some(answer),
        )
        .await;
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        let response = response.lock().await;
        let reply = response
            .content
            .iter()
            .find_map(MessageContent::as_tool_response)
            .expect("the declined call is answered");
        assert_eq!(reply.tool_result.as_ref().unwrap().is_error, Some(true));
        let text = response
            .content
            .iter()
            .filter_map(MessageContent::as_tool_response_text)
            .collect::<Vec<_>>()
            .join("\n");
        (text, card_count(&observed))
    }

    /// Only a person who refused this call on its card is said to have declined it. A
    /// card that was dismissed or that nobody answered, and an answer an ancestor's chat
    /// already gave, still refuse the call, and say that nobody allowed it.
    #[tokio::test]
    #[serial_test::serial]
    async fn only_a_person_who_refused_the_card_is_quoted() {
        for answer in [Permission::DenyOnce, Permission::AlwaysDeny] {
            let text = answered_text(|_| Vec::new(), answer.clone()).await;
            assert!(
                text.starts_with(PERSON_DECLINED_START),
                "{answer:?}: {text}"
            );
            assert!(says_a_person_declined(&text), "{answer:?}: {text}");
        }
        for answer in [Permission::Cancel, Permission::DenyUnanswered] {
            let text = answered_text(|_| Vec::new(), answer.clone()).await;
            assert_eq!(text, DECLINED_RESPONSE, "{answer:?}");
            assert!(!says_a_person_declined(&text), "{answer:?}");
        }
        assert!(DECLINED_RESPONSE.starts_with("Nobody allowed this tool call"));
        assert!(!DECLINED_RESPONSE.to_lowercase().contains("declined"));
        assert!(DECLINED_RESPONSE.contains("DO NOT attempt to call this tool again"));

        use crate::agents::approval_relay as relay;
        let f = fixture(true, HooksConfig::default()).await;
        let parent = f.parent.as_deref().unwrap();
        let first = request();
        let response = Arc::new(Mutex::new(Message::user()));
        let responses = HashMap::from([(first.id.clone(), response)]);
        let mut stream = f.agent.handle_approval_tool_requests(
            std::slice::from_ref(&first),
            Arc::new(Mutex::new(Vec::new())),
            &responses,
            None,
            &f.session,
            None,
            &[],
        );
        let route = relay::lookup_route(&shown_card(&mut stream).await, parent).unwrap();
        assert!(matches!(
            route.resolve(Permission::DenyOnce, parent),
            relay::ResolveOutcome::Resolved { .. }
        ));
        let no = PermissionConfirmation {
            principal_type: PrincipalType::Tool,
            permission: Permission::DenyOnce,
        };
        let authority = crate::pending_user_action::DecisionAuthority::for_test_proven();
        assert_eq!(
            route.deliver(&f.agent, no, authority).await,
            ConfirmationOutcome::Delivered
        );
        assert!(stream.next().await.is_none());
        let (text, cards) = refused_text(&f, |_| Vec::new(), Permission::DenyOnce).await;
        assert_eq!(cards, 0, "the ancestor's chat answered");
        assert_eq!(text, DECLINED_RESPONSE);
    }

    fn flagged_by(inspector: &str, request: &ToolRequest, reason: &str) -> InspectionResult {
        InspectionResult {
            tool_request_id: request.id.clone(),
            action: crate::tool_inspection::InspectionAction::RequireApproval(Some(format!(
                "card text: {reason}"
            ))),
            reason: reason.into(),
            confidence: 1.0,
            inspector_name: inspector.into(),
            finding_id: None,
        }
    }

    /// PERM-5. The model is told which operation was declined, that no other way
    /// to it is allowed, and that work which does not need it may go on.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_declined_call_names_what_was_flagged_and_lets_other_work_go_on() {
        let flagged = declined_text(|request| {
            vec![flagged_by(
                crate::security::sensitive_ops::SENSITIVE_OPS_INSPECTOR_NAME,
                request,
                "Sensitive file operation (recursively deletes /p/scratch/before)",
            )]
        })
        .await;
        let plain = declined_text(|_| Vec::new()).await;
        for text in [&flagged, &plain] {
            assert!(
                text.starts_with("The user has declined to run this tool."),
                "{text}"
            );
            assert!(text.contains(TOOL), "{text}");
            assert!(text.contains("another tool"), "{text}");
            assert!(text.contains("does not need it"), "{text}");
            assert!(text.contains("ask"), "{text}");
            assert!(!text.contains("STOP"), "{text}");
        }
        assert!(
            flagged.contains("recursively deletes /p/scratch/before"),
            "{flagged}"
        );
        // A decline is a decline, whatever words the operation held.
        let timeout = declined_text(|request| {
            vec![flagged_by(
                crate::security::sensitive_ops::SENSITIVE_OPS_INSPECTOR_NAME,
                request,
                "Sensitive file operation (writes to /etc/timeout.conf)",
            )]
        })
        .await;
        for text in [&flagged, &plain, &timeout] {
            assert_eq!(
                crate::agents::tool_errors::kind_from_text(text),
                crate::agents::tool_errors::ToolErrorKind::PermissionDenied,
                "{text}"
            );
        }
    }

    /// Only the two inspectors that describe the command itself are quoted. A
    /// card may show the person text that was never meant for the model.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_declined_call_does_not_pass_on_what_another_card_told_the_person() {
        let text = declined_text(|request| {
            vec![flagged_by(
                crate::security::global_memory::GLOBAL_MEMORY_INSPECTOR_NAME,
                request,
                "FOR-THE-PERSON-ONLY",
            )]
        })
        .await;
        assert!(!text.contains("FOR-THE-PERSON-ONLY"), "{text}");
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial_test::serial]
    async fn issue543_unattended_already_delegable_hook_allow_still_runs_only_the_probe() {
        let f = fixture(false, allow_hook()).await;
        let request = request();
        let response = Arc::new(Mutex::new(Message::user()));
        let futures = Arc::new(Mutex::new(Vec::new()));
        let observed = crate::user_surface::without_human_surface(drain(
            &f,
            &request,
            &[],
            response,
            Arc::clone(&futures),
            None,
        ))
        .await;
        assert_eq!(card_count(&observed), 0);
        let mut queued = std::mem::take(&mut *futures.lock().await);
        assert_eq!(
            queued.len(),
            1,
            "the already-authorized probe must reach dispatch"
        );
        let (id, mut stream) = queued.pop().unwrap();
        assert_eq!(id, request.id);
        let mut results = 0;
        while let Some(item) = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
        {
            if let ToolStreamItem::Result(result) = item {
                let result = result.unwrap();
                assert_eq!(result.is_error, Some(false));
                assert!(result.content.iter().any(|content| content
                    .as_text()
                    .is_some_and(|text| text.text == "ISSUE543_PROBE_RAN")));
                results += 1;
            }
        }
        assert_eq!(results, 1);
        assert_eq!(f.calls.load(Ordering::SeqCst), 1);
        assert_retired(&f, &observed).await;
    }
}
