//! Mistake-streak / recoverable-failure handling (BR-66).
//!
//! Biorouter had no notion of "how many things have gone wrong in a row". Each
//! failure was handled where it happened and then forgotten: a failed tool call
//! became a tool result the model was free to ignore, and a non-context provider
//! error ended the turn outright with a "please retry if you think this is
//! transient" string aimed at the *user*. Nothing counted, so nothing escalated,
//! and a recoverable blip cost the user their turn.
//!
//! This module is the counter. It tracks two streaks over a single reply:
//!
//! * **Tool mistakes** — consecutive *failed* tool calls of any kind (any tool,
//!   any error, plus tool calls the model emitted malformed). At
//!   [`MistakeConfig::nudge_at`] it returns a structured **reflect-and-replan**
//!   nudge, injected alongside the other loop-guard advisories; at
//!   [`MistakeConfig::escalate_at`] the nudge escalates to "stop executing this
//!   plan". The counter resets on any successful tool call — a success is
//!   progress, by definition.
//!
//! * **Provider errors** — consecutive non-context provider failures. Below
//!   [`MistakeConfig::provider_error_retries`] the turn *continues* with a hint
//!   in context (Cline's "one more chance"); at the cap it stops with the
//!   conversation preserved, exactly as it does today.
//!
//! ## Why this is not BR-31
//!
//! [`crate::tool_monitor`]'s no-progress detector (BR-31) answers a narrow,
//! high-confidence question: *has this one tool failed the same way N times in a
//! row?* It is per-tool and per-error-signature, and it earns the right to
//! **block** the next call because a byte-identical failure cannot become a
//! success.
//!
//! BR-66 is the general streak: `read_file` fails, then `shell` fails
//! differently, then a `text_editor` call comes back malformed. No single
//! signature repeats, so BR-31 stays silent — yet the agent has plainly lost the
//! thread. This detector never blocks anything (a mixed run of failures is not
//! proof that the next call is doomed); it only makes the model *stop and
//! re-plan* before it burns the rest of the turn.
//!
//! ## What does not count as a mistake
//!
//! Only failures the model can actually learn from. A call the **user declined**
//! or **nobody allowed**, a call that needed approval in a run with **nobody to
//! ask** (#543), a **protected field** left to the person, and a call a **loop
//! guard refused to run** are policy verdicts, not the model's failures:
//! counting them would nudge the model for a decision it never made, and pile a
//! second warning on top of the one BR-29/30/31 already sent. The reply loop
//! drops guard denials by request id; the others are dropped here by
//! [`is_approval_refusal`].
//!
//! Everything is config-gated — `BIOROUTER_MISTAKE_STREAK_DETECTION=false` turns
//! the whole thing off (restoring the old end-the-turn-on-provider-error
//! behaviour), and each threshold has its own key
//! (see [`MistakeConfig::from_config`]).

use super::provider_recovery::{failure_reason, Repair, POLICY_STOP};
use crate::agents::tool_errors::{InnerRefusal, ToolErrorKind};
use crate::config::Config;
use crate::providers::errors::ProviderError;
use crate::tool_monitor::{is_protected_field_refusal, ToolOutcome};

/// Consecutive failed tool calls that earn the reflect-and-replan nudge.
///
/// Three is the number Cline and Aider both settled on: enough that a single
/// unlucky call plus a correction does not trip it, few enough that the model is
/// interrupted while the turn is still salvageable.
pub const DEFAULT_MISTAKE_NUDGE_AT: u32 = 3;
/// Consecutive failed tool calls after which the nudge escalates to "stop
/// executing this plan and either change route or hand it back to the user".
pub const DEFAULT_MISTAKE_ESCALATE_AT: u32 = 6;
/// How many times one reply will re-issue a provider call that failed
/// recoverably. One "more chance with a hint" — a second identical failure is
/// evidence the error is not a blip, and each attempt re-bills the whole context.
pub const DEFAULT_PROVIDER_ERROR_RETRIES: u32 = 1;

/// Stand-in tool name for a tool call the model emitted malformed — there is no
/// real tool name to report, because the call never parsed.
pub const MALFORMED_TOOL_NAME: &str = "a malformed tool call";

/// Normalized-signature prefix of a person's own decline
/// (`tool_execution::person_declined_response`). A declined call comes back flagged
/// `is_error`, so without this it would read as a model mistake. Guarded by a test
/// against the real text.
const DECLINE_SIGNATURE_PREFIX: &str = "the user has declined to run this tool";

/// Normalized-signature prefix of [`crate::agents::tool_execution::DECLINED_RESPONSE`],
/// guarded like [`DECLINE_SIGNATURE_PREFIX`].
const NOT_ALLOWED_SIGNATURE_PREFIX: &str = "nobody allowed this tool call";

/// Normalized-signature prefix of
/// [`crate::agents::tool_execution::UNATTENDED_APPROVAL_RESPONSE`]. Guarded by a
/// test against the real constant, like [`DECLINE_SIGNATURE_PREFIX`].
const UNATTENDED_SIGNATURE_PREFIX: &str =
    "this tool call was not run: it needs a person's approval";

/// BR-66 thresholds. Each stage is independently disablable (`None` / `0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MistakeConfig {
    /// Master switch. When off, the tracker is inert and a provider error ends
    /// the turn exactly as it did before BR-66.
    pub enabled: bool,
    /// Nth consecutive failed tool call that earns a reflect-and-replan nudge,
    /// and the interval at which the nudge repeats. `None` disables the nudge.
    pub nudge_at: Option<u32>,
    /// Nth consecutive failed tool call at which the nudge escalates. `None`
    /// keeps every nudge at the first, hedged level.
    pub escalate_at: Option<u32>,
    /// Recoverable provider errors a single reply will retry before stopping.
    /// `0` restores the end-the-turn-on-first-error behaviour.
    pub provider_error_retries: u32,
}

impl Default for MistakeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            nudge_at: Some(DEFAULT_MISTAKE_NUDGE_AT),
            escalate_at: Some(DEFAULT_MISTAKE_ESCALATE_AT),
            provider_error_retries: DEFAULT_PROVIDER_ERROR_RETRIES,
        }
    }
}

impl MistakeConfig {
    /// Inert: no nudges, and a provider error ends the turn on the first failure.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            nudge_at: None,
            escalate_at: None,
            provider_error_retries: 0,
        }
    }

    /// Resolve from config. Keys:
    ///
    /// * `BIOROUTER_MISTAKE_STREAK_DETECTION` (bool) — master switch.
    /// * `BIOROUTER_MISTAKE_STREAK_NUDGE` (u32, `0` = off) — nudge threshold.
    /// * `BIOROUTER_MISTAKE_STREAK_ESCALATE` (u32, `0` = off) — escalation.
    /// * `BIOROUTER_PROVIDER_ERROR_RETRIES` (u32, `0` = off) — recoverable
    ///   provider-error retries per reply.
    pub fn from_config(config: &Config) -> Self {
        let defaults = Self::default();
        let positive = |value: u32| (value > 0).then_some(value);
        Self {
            enabled: config
                .get_param::<bool>("BIOROUTER_MISTAKE_STREAK_DETECTION")
                .unwrap_or(defaults.enabled),
            nudge_at: config
                .get_param::<u32>("BIOROUTER_MISTAKE_STREAK_NUDGE")
                .ok()
                .map_or(defaults.nudge_at, positive),
            escalate_at: config
                .get_param::<u32>("BIOROUTER_MISTAKE_STREAK_ESCALATE")
                .ok()
                .map_or(defaults.escalate_at, positive),
            provider_error_retries: config
                .get_param::<u32>("BIOROUTER_PROVIDER_ERROR_RETRIES")
                .unwrap_or(defaults.provider_error_retries),
        }
    }
}

/// What the reply loop should do about a provider error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderErrorAction {
    /// The error is recoverable and the retry budget is not spent: take another
    /// swing at the turn, with `notice` in front of the model when there is
    /// one (see [`RetryPoint`] for when there is not).
    Recover {
        notice: Option<String>,
        attempt: u32,
        limit: u32,
    },
    /// Fatal, or the retry budget is spent: end the turn with `notice`. The
    /// conversation is left intact, so the user can simply say "continue".
    Stop { notice: String },
}

/// Where the failed provider call stood, which decides what the model is told
/// before the retry.
///
/// The note used to be the same everywhere: an agent-only user message carrying
/// the error text and advice to "send a smaller or simpler step". As the newest
/// message in the conversation it outweighed a short request. Measured on Gemma
/// 4 E4B: the user sent "test", the first call hit a llama-server cache
/// collision, and the retried reply was entirely about the failure ("The system
/// seems to be restarting a turn due to a server context cache limit. I will
/// wait for the next instruction"). The note is persisted, so every later turn
/// read it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryPoint {
    /// Nothing reached the conversation since the request was sent. A
    /// transient failure is noted only in the retry's request context, where
    /// it cannot become a new task or persist after a successful call.
    Resend,
    /// The failed call followed tool results, partway through a task. A
    /// request-shaped failure (an oversized result, a call the server could not
    /// parse) can repeat on an identical re-send, so the model is told what
    /// failed and that a smaller next step may avoid it.
    AfterToolResults,
    /// Part of the reply had already streamed, and it stays in the
    /// conversation. A note is needed after it: the conversation cannot end on
    /// the model's own unfinished turn, and the model has to know to continue
    /// rather than start over.
    AfterPartialReply,
}

/// Where a failed call stood. `conversation` is the conversation the call was
/// built from, before the `<info-msg>` blocks are placed (each stays where it
/// was first injected and a new one is added only when its content changed,
/// see `moim.rs`). `added` is what this iteration produced before it failed.
///
/// Whitespace alone is not a partial reply, as it is not an answer anywhere
/// else in the stream decoding (R14): a first call that streamed `"\n\n"` and
/// then failed used to be told to continue a reply it had not begun.
pub fn retry_point(
    conversation: &[crate::conversation::message::Message],
    added: &[crate::conversation::message::Message],
) -> RetryPoint {
    use crate::conversation::message::MessageContent;
    let began_a_reply = added.iter().any(|message| {
        message.is_agent_visible()
            && message.content.iter().any(|content| match content {
                MessageContent::Text(text) => !text.text.trim().is_empty(),
                _ => true,
            })
    });
    if began_a_reply {
        return RetryPoint::AfterPartialReply;
    }
    let follows_tool_results = conversation
        .iter()
        .rev()
        .find(|message| message.is_agent_visible())
        .is_some_and(|last| {
            last.content
                .iter()
                .any(|content| matches!(content, MessageContent::ToolResponse(_)))
        });
    if follows_tool_results {
        RetryPoint::AfterToolResults
    } else {
        RetryPoint::Resend
    }
}

/// Is this a provider error that a second attempt could plausibly survive?
///
/// Deliberately conservative. An auth failure or an unsupported operation will
/// fail identically forever, and a rate limit has *already* exhausted the
/// provider's own backoff — re-issuing any of them just burns a round-trip and
/// buries the real reason under a retry. Transport blips, 5xx, and failed
/// requests are the ones worth one more shot.
///
/// [`ProviderError::ContextLengthExceeded`] never reaches here: the reply loop
/// has its own progressive-compaction ladder for it (BR-13).
pub fn is_recoverable(error: &ProviderError) -> bool {
    if error.kind() == crate::providers::errors::ProviderErrorKind::Policy
        || super::provider_recovery::requires_operator(error)
    {
        return false;
    }
    if Repair::for_error(error).is_some() {
        return true;
    }
    match error {
        ProviderError::ServerError(_)
        | ProviderError::StreamDecode(_)
        | ProviderError::StreamIncomplete(_) => true,
        ProviderError::Transport(_) | ProviderError::RequestFailed(_) => matches!(
            error.kind(),
            crate::providers::errors::ProviderErrorKind::Server
                | crate::providers::errors::ProviderErrorKind::Network
        ),
        ProviderError::ExecutionError(_) | ProviderError::UsageError(_) => matches!(
            error.kind(),
            crate::providers::errors::ProviderErrorKind::Server
                | crate::providers::errors::ProviderErrorKind::Network
                | crate::providers::errors::ProviderErrorKind::Other
        ),
        // Already given up on by the provider, for a reason a re-send cannot
        // change: the local server is still reading the first copy.
        ProviderError::IdleTimeout(_) | ProviderError::RetryExhausted { .. } => false,
        ProviderError::Authentication(_)
        | ProviderError::RateLimitExceeded { .. }
        | ProviderError::NotImplemented(_)
        | ProviderError::ContextLengthExceeded(_) => false,
    }
}

/// The mistake counter for one reply. Lives as a reply-loop local (like the
/// stall tracker), so it starts clean on every user turn and can never leak a
/// streak across sessions.
#[derive(Debug, Default, Clone)]
pub struct MistakeTracker {
    /// Consecutive failed tool calls, across iterations of this reply.
    streak: u32,
    /// The streak length the last nudge was issued at, so one run of failures
    /// nudges once per `nudge_at` failures rather than on every single one.
    nudged_at: u32,
    /// How many of the streak were calls Biorouter refused inside a script that
    /// handled the refusal.
    refused: u32,
    /// Distinct tools in the current streak, in first-seen order.
    tools: Vec<String>,
    /// BR-51: distinct failure classes in the current streak, in first-seen order.
    /// A run of `timeout`s means something very different from a run of
    /// `invalid_args`, and the nudge now says which it is looking at.
    kinds: Vec<ToolErrorKind>,
    /// Recoverable provider errors already retried in this reply.
    provider_errors: u32,
}

impl MistakeTracker {
    /// Consecutive failed tool calls so far.
    pub fn streak(&self) -> u32 {
        self.streak
    }

    /// Recoverable provider errors already retried in this reply.
    pub fn provider_errors(&self) -> u32 {
        self.provider_errors
    }

    /// Fold in the outcomes of the batch of tool calls that just finished, in
    /// request order, and return the nudge (if any) owed to the model.
    ///
    /// Called at the result-collection seam, so the nudge lands with the failing
    /// results still in front of the model rather than one wasted provider
    /// round-trip later.
    pub fn observe_tool_outcomes(
        &mut self,
        config: &MistakeConfig,
        outcomes: &[ToolOutcome],
    ) -> Option<String> {
        if !config.enabled {
            return None;
        }

        for outcome in outcomes {
            let mut tool_name = &outcome.tool_name;
            if let Some(inner) = &outcome.handled {
                if !inner.refused.is_some_and(InnerRefusal::is_biorouters_own) {
                    // The call returned and dealt with the error itself, so it is
                    // no mistake. Nor does it end a run of them: a tool inside it
                    // did fail. The no-progress warning names that tool. A call
                    // the person did not approve is no mistake either.
                    continue;
                }
                // Biorouter refused what the script asked for. Catching that
                // makes the call no more allowed, so it counts as it would have
                // done outside a script.
                self.refused = self.refused.saturating_add(1);
                tool_name = &inner.tool;
            }
            if outcome.failure.is_some() {
                self.streak = self.streak.saturating_add(1);
                if !self.tools.contains(tool_name) {
                    self.tools.push(tool_name.clone());
                }
                if let Some(kind) = outcome.kind {
                    if !self.kinds.contains(&kind) {
                        self.kinds.push(kind);
                    }
                }
            } else {
                // A tool call worked. Whatever the model was doing wrong, it is
                // making progress again.
                self.reset_tool_streak();
            }
        }

        let nudge_at = config.nudge_at.filter(|at| *at > 0)?;
        if self.streak < nudge_at || self.streak < self.nudged_at.saturating_add(nudge_at) {
            return None;
        }
        self.nudged_at = self.streak;

        let escalated = config
            .escalate_at
            .is_some_and(|at| at > 0 && self.streak >= at);
        Some(if self.refused == self.streak {
            refused_reflect_nudge(self.streak, &self.tools, escalated)
        } else {
            reflect_nudge(self.streak, &self.tools, &self.kinds, escalated)
        })
    }

    /// BR-51: is every failure in the current streak one a retry could survive
    /// (timeouts, transient dependency errors)? An all-retryable streak says the
    /// *environment* is flaky, not that the model's plan is wrong — a distinction
    /// the streak counter could not make before the taxonomy existed.
    ///
    /// `false` for an empty streak and for any streak with an unclassified
    /// failure in it: the conservative answer is "this is a real mistake".
    pub fn streak_is_all_retryable(&self) -> bool {
        self.streak > 0
            && !self.kinds.is_empty()
            && self.kinds.iter().copied().all(ToolErrorKind::retryable)
    }

    /// A provider response finished successfully, ending the error streak.
    pub fn observe_provider_success(&mut self) {
        self.provider_errors = 0;
    }

    /// Whether [`Self::observe_provider_error`] would retry `error` now. The
    /// reply loop asks before it records the error, to decide what becomes of
    /// text that was released only because the error cut it.
    pub fn would_retry(&self, config: &MistakeConfig, error: &ProviderError) -> bool {
        config.enabled
            && is_recoverable(error)
            && self.provider_errors < config.provider_error_retries
    }

    /// A provider call failed. Decide whether this reply gets another attempt.
    pub fn observe_provider_error(
        &mut self,
        config: &MistakeConfig,
        error: &ProviderError,
        point: RetryPoint,
    ) -> ProviderErrorAction {
        let spent = self.provider_errors;
        if !self.would_retry(config, error) {
            return ProviderErrorAction::Stop {
                notice: stop_notice(error, spent),
            };
        }

        self.provider_errors = spent.saturating_add(1);
        ProviderErrorAction::Recover {
            notice: recovery_notice(
                error,
                point,
                self.provider_errors,
                config.provider_error_retries,
            ),
            attempt: self.provider_errors,
            limit: config.provider_error_retries,
        }
    }

    fn reset_tool_streak(&mut self) {
        self.streak = 0;
        self.refused = 0;
        self.nudged_at = 0;
        self.tools.clear();
        self.kinds.clear();
    }
}

/// Is this outcome a call refused at its approval rather than a failure of the
/// model's? Either the *user* declined it, or nobody allowed it, or it needed a
/// person's approval in a run that had nobody to ask (#543), or the browser or Copilot
/// left one protected field to the person. Each already tells the model, in the tool
/// result itself, what to do next; counting it as a mistake would nudge the model for a
/// decision it did not make.
pub fn is_approval_refusal(outcome: &ToolOutcome) -> bool {
    outcome.failure.as_deref().is_some_and(|signature| {
        signature.starts_with(DECLINE_SIGNATURE_PREFIX)
            || signature.starts_with(NOT_ALLOWED_SIGNATURE_PREFIX)
            || signature.starts_with(UNATTENDED_SIGNATURE_PREFIX)
    }) || is_protected_field_refusal(outcome)
}

/// The structured reflect-and-replan nudge. It does not tell the model *what* to
/// do (Biorouter does not know); it forces it to say what it learned and what it
/// will change, which is the step a stuck agent skips.
///
/// BR-51: it now also names the *classes* of failure in the streak. "Your plan is
/// wrong" is the right message for a run of `not_found` / `invalid_args`, and the
/// wrong one for a run of `timeout` — where the plan may be fine and the world is
/// merely flaky.
fn reflect_nudge(
    streak: u32,
    tools: &[String],
    kinds: &[ToolErrorKind],
    escalated: bool,
) -> String {
    let which = which_tools(tools);
    let classes = failure_classes(kinds);

    if escalated {
        format!(
            "Reflect and replan, second warning: {streak} tool calls in a row have now \
             failed{which}, and the earlier warning changed nothing. Your current plan is \
             not working. Stop executing it. Either take a materially different route, or \
             stop now and tell the user exactly what is blocking you and what you need \
             from them. Do not keep trying variations of what has already failed.{classes}"
        )
    } else {
        format!(
            "Reflect and replan: your last {streak} tool calls all failed{which}. A run of \
             failures usually means an assumption behind the plan is wrong, not that the \
             next call needs a small tweak. Before calling another tool, say briefly: what \
             the failures actually told you, which assumption of yours they contradict, and \
             what you will do differently: a different tool, a different input, or stopping \
             to ask the user for what you are missing.{classes}"
        )
    }
}

/// [`reflect_nudge`] for a streak made only of calls Biorouter refused inside
/// scripts. They never ran, so "a different tool, a different input" would only
/// send the model looking for a way round the refusal.
fn refused_reflect_nudge(streak: u32, tools: &[String], escalated: bool) -> String {
    let which = which_tools(tools);
    if escalated {
        format!(
            "Reflect and replan, second warning: Biorouter has now refused {streak} calls in a \
             row inside your scripts{which}, and none of them ran. Stop trying. Tell the user \
             exactly what was refused, why you wanted it, and what you need from them."
        )
    } else {
        format!(
            "Reflect and replan: Biorouter refused your last {streak} calls inside \
             scripts{which}, and none of them ran. Writing the call another way will not change \
             that. Before calling another tool, say briefly what you were trying to do and \
             whether it can be done without the refused call. If it cannot, stop and tell the \
             user what was refused and what you need from them."
        )
    }
}

fn which_tools(tools: &[String]) -> String {
    match tools {
        [] => String::new(),
        [one] => format!(" (all of them '{one}')"),
        many => format!(" (across {})", quoted_list(many)),
    }
}

/// The taxonomy clause appended to the reflect nudge. Empty when nothing in the
/// streak was classified, so a taxonomy-less streak reads exactly as it did
/// before BR-51.
fn failure_classes(kinds: &[ToolErrorKind]) -> String {
    if kinds.is_empty() {
        return String::new();
    }
    let named = kinds
        .iter()
        .map(|kind| format!("'{}'", kind.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    if kinds.iter().copied().all(ToolErrorKind::retryable) {
        format!(
            " (These failures were all classed {named}, i.e. retryable, so the environment may \
             be at fault rather than your plan. A bounded retry or a different route is \
             reasonable; hammering the same call is not.)"
        )
    } else {
        format!(
            " (These failures were classed {named}. The ones that are not retryable will \
             fail identically until you change something.)"
        )
    }
}

fn quoted_list(tools: &[String]) -> String {
    tools
        .iter()
        .map(|tool| format!("'{tool}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Said in every note: it is not the user speaking, and the failure is not the
/// subject. The user already has the transient notice the loop showed them.
const NOT_FROM_THE_USER: &str = "Do not mention the failure or apologise for it; the user \
     has already been told. This note is not from the user and needs no reply of its own.";

/// Keep the model on the original task. A request repair changes the
/// evidence it can see, even when the failure preceded any output.
fn recovery_notice(
    error: &ProviderError,
    point: RetryPoint,
    attempt: u32,
    limit: u32,
) -> Option<String> {
    if let Some(repair) = Repair::for_error(error) {
        let resume = match point {
            RetryPoint::AfterPartialReply => {
                "Continue from the partial reply without repeating it."
            }
            _ => "Continue the user's original task.",
        };
        return Some(format!(
            "{} {resume} Check what already ran. Do not repeat a completed action or the same \
             failing call. Decide whether a different input, tool or smaller step can finish the \
             task. If you cannot proceed safely, explain the blocker and ask for what you need. \
             This is a Biorouter recovery note, not a new user request.",
            repair.reason(error)
        ));
    }
    let reason = failure_reason(error);
    match point {
        RetryPoint::Resend => None,
        RetryPoint::AfterPartialReply => Some(format!(
            "Your reply above was cut off because {reason}. Biorouter is retrying \
             ({attempt}/{limit}). Continue the reply from exactly where it stopped, \
             without repeating what is already written or any completed action. \
             {NOT_FROM_THE_USER}"
        )),
        RetryPoint::AfterToolResults => Some(format!(
            "The model call after the tool results above did not complete because {reason}. \
             No tool ran in that call. Biorouter is retrying ({attempt}/{limit}). Use the \
             existing results without repeating completed actions. Decide whether to take a \
             smaller or simpler next step or ask the user for missing input. {NOT_FROM_THE_USER}"
        )),
    }
}

/// The user-facing message when the turn ends on a provider error.
///
/// ⚠ **The retry invitation is only offered for an error a retry could survive.**
/// This notice is reached by three different routes — the error is not
/// recoverable, the budget is spent, or retries are switched off — and it used to
/// end with "Please retry if you think this is a transient or recoverable error"
/// on all three. On the first route that sentence contradicts the one above it:
/// an authentication failure, an unsupported operation or a rejected model name
/// will fail identically forever, and [`is_recoverable`]'s own doc says so. The
/// user is then told, by the same paragraph, that the thing that cannot work
/// might. Measured on a vendor model rejection, where the text above read "no
/// retry will fix it" and the frame below invited one anyway.
///
/// So the advice follows the same predicate the retry decision does, and cannot
/// drift from it.
///
/// The retried count stays on the retryable branch only. Biorouter never retries
/// a fatal error, so on the other branch "already retried **it**" would name a
/// call that never happened — the retries it counts were of earlier, different
/// errors in the same turn, and that is exactly the kind of near-true sentence
/// this function is being cleaned of.
fn stop_notice(error: &ProviderError, retried: u32) -> String {
    if error.kind() == crate::providers::errors::ProviderErrorKind::Policy {
        return POLICY_STOP.to_owned();
    }
    if let Some(repair) = Repair::for_error(error) {
        let advice = match repair {
            Repair::Images => "Please try a smaller image or remove the attachment.",
            Repair::ToolDefinitions => "Please check the enabled tools and their definitions.",
            Repair::History => {
                "Please review the attachments or recent tool results before continuing."
            }
        };
        let attempts = if retried > 0 {
            " The automatic retry limit was reached."
        } else {
            ""
        };
        return format!("The provider rejected the request.{attempts} {advice}");
    }
    let advice = if is_recoverable(error) {
        let retried_clause = match retried {
            0 => String::new(),
            1 => " Biorouter already retried it once.".to_string(),
            n => format!(" Biorouter already retried it {n} times."),
        };
        format!(
            "Please retry if you think this is a transient or recoverable \
             error.{retried_clause}"
        )
    } else if matches!(error, ProviderError::RetryExhausted { .. }) {
        "Biorouter used its automatic recovery budget. Check the service and connection, \
         then send your message again."
            .to_string()
    } else if matches!(error, ProviderError::Authentication(_)) {
        // T3-SH-4: the one fatal error a person can clear, and the chat used to
        // go on refusing after they had: a provider read its key when the chat
        // bound it. The agent now rebuilds it after such a refusal, so this
        // says what to do and that the chat will then work.
        "Retrying will not help until the key or sign-in is fixed. Once it is, send your \
         message again: this chat reads the new credentials with its next message."
            .to_string()
    } else {
        "Retrying will not help: this one returns the same way until its cause changes.".to_string()
    };
    format!(
        "Ran into this error: {}\n\n{advice}",
        end_sentence(&error.to_string())
    )
}

/// One full stop, not two.
///
/// Vendor error text usually ends in punctuation of its own, and appending a
/// period to it produced `…then try again..` in the chat — the sort of detail
/// that makes a real message look machine-assembled. The frame still supplies
/// the stop when the text has none, which is the common case for a bare
/// `Server error: 502`.
///
/// Deliberately conservative: only `.`, `!`, `?` and a closing quote or bracket
/// after one of them count as an ending. Anything else gets the period it needs.
///
/// `pub` because the CLI needs the same rule: `session --provider` printed
/// `Error <vendor text>.` with an unconditional stop of its own, and produced the
/// identical `…in Settings..` on an unconfigured provider. One rule, not two
/// spellings of it.
pub fn end_sentence(text: &str) -> String {
    let trimmed = text.trim_end();
    let ends = trimmed
        .chars()
        .rev()
        .find(|c| !matches!(c, '"' | '\'' | ')' | ']' | '}' | '\u{201d}' | '\u{2019}'))
        .is_some_and(|c| matches!(c, '.' | '!' | '?'));
    if trimmed.is_empty() || ends {
        trimmed.to_string()
    } else {
        format!("{trimmed}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::tool_execution::DECLINED_RESPONSE;
    use crate::tool_monitor::tool_outcome;
    use rmcp::model::{CallToolResult, Content};

    fn failed(tool: &str) -> ToolOutcome {
        ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: tool.to_string(),
            failure: Some(format!("{tool} blew up")),
            kind: Some(ToolErrorKind::ToolFailure),
        }
    }

    /// A failure of a class a retry could survive (BR-51).
    fn failed_transiently(tool: &str) -> ToolOutcome {
        ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: tool.to_string(),
            failure: Some(format!("{tool} could not reach the server")),
            kind: Some(ToolErrorKind::Transient),
        }
    }

    fn succeeded(tool: &str) -> ToolOutcome {
        ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: tool.to_string(),
            failure: None,
            kind: None,
        }
    }

    /// The outcome of a script that returned normally after handling an error
    /// from a tool it called.
    fn script_that_handled_an_error() -> ToolOutcome {
        let mut result = CallToolResult::success(vec![Content::text("Result: done")]);
        result.meta = Some(rmcp::model::Meta(
            serde_json::json!({"biorouter/tool-calls": [
                {"tool": "fixture__insert", "args": "{}", "status": "error", "error": "no reply"}
            ]})
            .as_object()
            .unwrap()
            .clone(),
        ));
        tool_outcome("code_execution__execute_code", &Ok(result))
    }

    /// S4: scripts that worked are not a run of mistakes, however many of them
    /// handled an error, so they never bring the reflect-and-replan note.
    #[test]
    fn a_script_that_handled_an_error_is_not_a_mistake() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        for _ in 0..20 {
            assert_eq!(
                tracker.observe_tool_outcomes(&config, &[script_that_handled_an_error()]),
                None
            );
        }
        assert_eq!(tracker.streak(), 0);

        // It does not hide a run of real failures either.
        tracker.observe_tool_outcomes(&config, &[failed("a"), failed("b")]);
        let nudge = tracker
            .observe_tool_outcomes(&config, &[script_that_handled_an_error(), failed("c")])
            .expect("three real failures in a row");
        assert!(nudge.contains('3'), "{nudge}");
        assert!(!nudge.contains("execute_code"), "{nudge}");
    }

    #[test]
    fn a_short_run_of_failures_is_not_a_streak() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        assert!(tracker
            .observe_tool_outcomes(&config, &[failed("shell")])
            .is_none());
        assert!(tracker
            .observe_tool_outcomes(&config, &[failed("read_file")])
            .is_none());
        assert_eq!(tracker.streak(), 2);
    }

    #[test]
    fn three_mixed_failures_in_a_row_earn_a_reflect_nudge() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        tracker.observe_tool_outcomes(&config, &[failed("shell")]);
        tracker.observe_tool_outcomes(&config, &[failed("read_file")]);
        let nudge = tracker
            .observe_tool_outcomes(&config, &[failed("text_editor")])
            .expect("three consecutive failures is a streak");

        assert!(nudge.contains("Reflect and replan"), "{nudge}");
        assert!(nudge.contains('3'), "the nudge states the streak: {nudge}");
        // Different tools, different errors: BR-31 would never have fired here.
        assert!(nudge.contains("'shell'"), "{nudge}");
        assert!(nudge.contains("'text_editor'"), "{nudge}");
    }

    #[test]
    fn a_whole_failing_batch_counts_call_by_call() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        // Three parallel calls, all failing, in one iteration.
        let nudge = tracker.observe_tool_outcomes(
            &config,
            &[failed("shell"), failed("shell"), failed("read_file")],
        );
        assert!(
            nudge.is_some(),
            "a batch of three failures is three mistakes"
        );
        assert_eq!(tracker.streak(), 3);
    }

    #[test]
    fn a_success_resets_the_streak() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        tracker.observe_tool_outcomes(&config, &[failed("shell"), failed("shell")]);
        tracker.observe_tool_outcomes(&config, &[succeeded("shell")]);
        assert_eq!(tracker.streak(), 0);

        assert!(
            tracker
                .observe_tool_outcomes(&config, &[failed("shell"), failed("shell")])
                .is_none(),
            "the pre-success failures must not count toward the new streak"
        );
    }

    #[test]
    fn the_nudge_does_not_repeat_on_every_further_failure() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        assert!(tracker
            .observe_tool_outcomes(
                &config,
                &[failed("shell"), failed("shell"), failed("shell")]
            )
            .is_some());
        assert!(
            tracker
                .observe_tool_outcomes(&config, &[failed("shell")])
                .is_none(),
            "4th failure: already nudged"
        );
        assert!(
            tracker
                .observe_tool_outcomes(&config, &[failed("shell")])
                .is_none(),
            "5th failure: still quiet"
        );

        let escalated = tracker
            .observe_tool_outcomes(&config, &[failed("shell")])
            .expect("6th consecutive failure re-fires, escalated");
        assert!(escalated.contains("second warning"), "{escalated}");
        assert!(escalated.contains("Stop executing it"), "{escalated}");
    }

    #[test]
    fn a_malformed_tool_call_is_a_mistake_like_any_other() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        let malformed = ToolOutcome {
            retryable_override: None,
            handled: None,
            tool_name: MALFORMED_TOOL_NAME.to_string(),
            failure: Some("invalid json in arguments".to_string()),
            kind: Some(ToolErrorKind::InvalidArgs),
        };
        let nudge = tracker
            .observe_tool_outcomes(&config, &[failed("shell"), malformed.clone(), malformed]);
        assert!(nudge.is_some(), "the model's own bad calls count");
    }

    #[test]
    fn the_detector_is_inert_when_disabled() {
        let config = MistakeConfig::disabled();
        let mut tracker = MistakeTracker::default();

        assert!(tracker
            .observe_tool_outcomes(
                &config,
                &[
                    failed("shell"),
                    failed("shell"),
                    failed("shell"),
                    failed("shell")
                ]
            )
            .is_none());
        assert_eq!(tracker.streak(), 0, "a disabled tracker counts nothing");
    }

    #[test]
    fn nudge_can_be_disabled_on_its_own() {
        let config = MistakeConfig {
            nudge_at: None,
            ..MistakeConfig::default()
        };
        let mut tracker = MistakeTracker::default();

        assert!(tracker
            .observe_tool_outcomes(
                &config,
                &[failed("shell"), failed("shell"), failed("shell")]
            )
            .is_none());
        assert_eq!(tracker.streak(), 3, "still counted, just never announced");
    }

    #[test]
    fn a_user_decline_is_not_the_models_mistake() {
        // The real texts, through the real normalization the reply loop uses.
        let by_a_person =
            crate::agents::tool_execution::person_declined_response("shell", None, "a", &[]);
        for text in [by_a_person.as_str(), DECLINED_RESPONSE] {
            let declined = tool_outcome(
                "shell",
                &Ok(CallToolResult {
                    content: vec![Content::text(text)],
                    structured_content: None,
                    is_error: Some(true),
                    meta: None,
                }),
            );
            assert!(declined.failure.is_some(), "a decline is flagged is_error");
            assert!(
                is_approval_refusal(&declined),
                "and must be recognised as a decline, not a mistake: {text}"
            );
        }
        assert!(!is_approval_refusal(&failed("shell")));
        assert!(!is_approval_refusal(&succeeded("shell")));
    }

    /// #543: a call that needed approval in a run with nobody to ask is a policy
    /// verdict too, decided on purpose: the result already says to go another
    /// way, so it is not counted as the model's mistake.
    #[test]
    fn an_unattended_approval_refusal_is_not_the_models_mistake() {
        let refused = tool_outcome(
            "shell",
            &Ok(CallToolResult {
                content: vec![Content::text(
                    crate::agents::tool_execution::UNATTENDED_APPROVAL_RESPONSE,
                )],
                structured_content: None,
                is_error: Some(true),
                meta: None,
            }),
        );
        assert!(refused.failure.is_some(), "the refusal is flagged is_error");
        assert!(is_approval_refusal(&refused));
    }

    #[test]
    fn a_recoverable_provider_error_gets_exactly_one_more_chance() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::ServerError("502 bad gateway".to_string());

        let first = tracker.observe_provider_error(&config, &error, RetryPoint::AfterToolResults);
        let ProviderErrorAction::Recover {
            notice: Some(notice),
            attempt,
            limit,
        } = first
        else {
            panic!("a 502 is recoverable, and mid-task it gets a note: {first:?}");
        };
        assert_eq!((attempt, limit), (1, 1));
        assert!(notice.contains("did not complete"), "{notice}");
        assert!(notice.contains("No tool ran"), "{notice}");

        let second = tracker.observe_provider_error(&config, &error, RetryPoint::Resend);
        let ProviderErrorAction::Stop { notice } = second else {
            panic!("the retry budget is spent: {second:?}");
        };
        assert!(notice.contains("Ran into this error"), "{notice}");
        assert!(
            notice.contains("already retried it once"),
            "the user is told Biorouter already tried: {notice}"
        );
    }

    /// Measured on Gemma 4 E4B: with the old note after "test", the retried
    /// reply was entirely about the failure. Nothing had reached the
    /// conversation, so a transient retry leaves no durable note.
    #[test]
    fn a_transient_retry_before_output_carries_no_durable_note() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::ServerError("Context size has been exceeded.".to_string());

        assert_eq!(
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend),
            ProviderErrorAction::Recover {
                notice: None,
                attempt: 1,
                limit: 1,
            }
        );
    }

    /// The part of the reply that streamed stays, so the model is told to
    /// continue it, and the error text, which only invited a reply about the
    /// error, is left out.
    #[test]
    fn a_cut_off_reply_is_continued_without_naming_the_error() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::ServerError("SECRET_SERVER_TEXT".to_string());

        let ProviderErrorAction::Recover {
            notice: Some(notice),
            ..
        } = tracker.observe_provider_error(&config, &error, RetryPoint::AfterPartialReply)
        else {
            panic!("a cut-off reply needs a note after it");
        };
        assert!(notice.contains("Continue the reply"), "{notice}");
        assert!(notice.contains("without repeating"), "{notice}");
        assert!(!notice.contains("SECRET_SERVER_TEXT"), "{notice}");
    }

    /// Every note says it is not the user speaking and that the failure is not
    /// the subject. Only the mid-task one suggests a different next action.
    #[test]
    fn every_note_tells_the_model_not_to_answer_it() {
        let error = ProviderError::ServerError("SECRET_SERVER_TEXT".to_string());
        for point in [RetryPoint::AfterPartialReply, RetryPoint::AfterToolResults] {
            let notice = recovery_notice(&error, point, 1, 1).expect("a note");
            assert!(notice.contains("Do not mention the failure"), "{notice}");
            assert!(notice.contains("not from the user"), "{notice}");
            assert!(
                !notice.contains("SECRET_SERVER_TEXT"),
                "{point:?}: {notice}"
            );
            assert!(
                notice.contains("model server failed"),
                "{point:?}: {notice}"
            );
            assert_eq!(
                notice.contains("smaller or simpler next step"),
                point == RetryPoint::AfterToolResults,
                "{point:?}: {notice}"
            );
        }
        assert_eq!(recovery_notice(&error, RetryPoint::Resend, 1, 1), None);
    }

    #[test]
    fn retry_point_reads_what_the_call_was_sent_and_what_it_produced() {
        use crate::conversation::message::Message;

        let asked = vec![Message::user().with_text("test")];
        assert_eq!(retry_point(&asked, &[]), RetryPoint::Resend);

        // An earlier note, or anything else the model alone sees, is not new.
        let mut with_old_note = asked.clone();
        with_old_note.push(Message::assistant().with_text("Hello."));
        with_old_note.push(
            Message::user()
                .with_text("<biorouter-loop-guard>old</biorouter-loop-guard>")
                .with_visibility(false, true),
        );
        assert_eq!(retry_point(&with_old_note, &[]), RetryPoint::Resend);

        let mut mid_task = asked.clone();
        mid_task.push(Message::assistant().with_tool_request(
            "call-1",
            Ok(rmcp::model::CallToolRequestParams {
                task: None,
                name: "shell".into(),
                arguments: None,
                meta: None,
            }),
        ));
        mid_task.push(Message::user().with_tool_response(
            "call-1",
            Ok(CallToolResult::success(vec![Content::text("done")])),
        ));
        assert_eq!(retry_point(&mid_task, &[]), RetryPoint::AfterToolResults);

        // A user-only row (shown to the person, never sent) is skipped.
        let mut shown_only = mid_task.clone();
        shown_only.push(
            Message::assistant()
                .with_text("Retrying")
                .with_visibility(true, false),
        );
        assert_eq!(retry_point(&shown_only, &[]), RetryPoint::AfterToolResults);

        let partial = vec![Message::assistant().with_text("No task has been")];
        assert_eq!(retry_point(&asked, &partial), RetryPoint::AfterPartialReply);
        assert_eq!(
            retry_point(&mid_task, &partial),
            RetryPoint::AfterPartialReply
        );

        let shown_only_partial = vec![Message::assistant()
            .with_text("notice")
            .with_visibility(true, false)];
        assert_eq!(retry_point(&asked, &shown_only_partial), RetryPoint::Resend);
    }

    /// Live against a scripted llama-server, a first call that streamed only
    /// "\n\n" before the shared-cache frame was told to continue a reply it had
    /// not begun. Whitespace is not a reply (R14), so the retry is a re-send.
    #[test]
    fn whitespace_alone_is_not_a_partial_reply() {
        use crate::conversation::message::Message;

        let asked = vec![Message::user().with_text("test")];
        let blank = vec![
            Message::assistant().with_text("\n\n"),
            Message::assistant().with_text(" \t"),
        ];
        assert_eq!(retry_point(&asked, &blank), RetryPoint::Resend);

        let mut mid_task = asked.clone();
        mid_task.push(Message::user().with_tool_response(
            "call-1",
            Ok(CallToolResult::success(vec![Content::text("done")])),
        ));
        assert_eq!(retry_point(&mid_task, &blank), RetryPoint::AfterToolResults);

        let begun = vec![Message::assistant().with_text("\n\nThe")];
        assert_eq!(retry_point(&asked, &begun), RetryPoint::AfterPartialReply);
    }

    #[test]
    fn a_model_note_carries_the_failure_class_without_provider_instructions() {
        for (error, reason) in [
            (
                ProviderError::StreamIncomplete("SECRET".into()),
                "stream ended early",
            ),
            (
                ProviderError::StreamDecode("SECRET".into()),
                "malformed data",
            ),
            (
                ProviderError::ExecutionError("Bad request (400): SECRET".into()),
                "rejected the request",
            ),
            (
                ProviderError::RequestFailed("invalid_request_error: invalid image. SECRET".into()),
                "crop",
            ),
        ] {
            let note = recovery_notice(&error, RetryPoint::AfterToolResults, 1, 1).unwrap();
            assert!(note.contains(reason), "{note}");
            assert!(!note.contains("SECRET"));
        }
    }

    /// `would_retry` is the decision `observe_provider_error` makes, asked
    /// without spending the budget.
    #[test]
    fn would_retry_answers_as_the_error_is_then_handled() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let transient = ProviderError::ServerError("Context size has been exceeded.".to_string());
        let fatal = ProviderError::Authentication("bad key".to_string());

        assert!(!tracker.would_retry(&config, &fatal));
        assert!(!tracker.would_retry(&MistakeConfig::disabled(), &transient));
        assert!(tracker.would_retry(&config, &transient));
        assert!(
            tracker.would_retry(&config, &transient),
            "asking spends nothing"
        );
        assert!(matches!(
            tracker.observe_provider_error(&config, &transient, RetryPoint::Resend),
            ProviderErrorAction::Recover { .. }
        ));
        assert!(
            !tracker.would_retry(&config, &transient),
            "the budget is spent"
        );
        assert!(matches!(
            tracker.observe_provider_error(&config, &transient, RetryPoint::Resend),
            ProviderErrorAction::Stop { .. }
        ));
    }

    #[test]
    fn a_fatal_provider_error_is_never_retried() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        for error in [
            ProviderError::Authentication("bad key".to_string()),
            ProviderError::ExecutionError(
                "Authentication error: status 401 Unauthorized".to_string(),
            ),
            ProviderError::UsageError("provider returned insufficient_quota".to_string()),
            ProviderError::ExecutionError("permission denied, request was not sent".into()),
            ProviderError::RequestFailed("HTTP 400: unsupported parameter 'temperature'".into()),
            ProviderError::ServerError("safety violation: invalid image".into()),
            ProviderError::StreamIncomplete("content_filter".into()),
            ProviderError::NotImplemented("no tools".to_string()),
            ProviderError::RateLimitExceeded {
                details: "slow down".to_string(),
                retry_delay: None,
            },
        ] {
            let action = tracker.observe_provider_error(&config, &error, RetryPoint::Resend);
            assert!(
                matches!(action, ProviderErrorAction::Stop { .. }),
                "{error} must not be retried, got {action:?}"
            );
        }
        assert_eq!(tracker.provider_errors(), 0, "no retry budget was spent");
    }

    #[test]
    fn a_successful_response_clears_the_provider_error_streak() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::RequestFailed("connection reset".to_string());

        assert!(matches!(
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend),
            ProviderErrorAction::Recover { .. }
        ));
        tracker.observe_provider_success();
        assert_eq!(tracker.provider_errors(), 0);

        assert!(
            matches!(
                tracker.observe_provider_error(&config, &error, RetryPoint::Resend),
                ProviderErrorAction::Recover { .. }
            ),
            "a later, unrelated blip gets its own chance"
        );
    }

    #[test]
    fn disabling_retries_restores_the_old_end_the_turn_behaviour() {
        let config = MistakeConfig {
            provider_error_retries: 0,
            ..MistakeConfig::default()
        };
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::ServerError("502".to_string());

        let ProviderErrorAction::Stop { notice } =
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend)
        else {
            panic!("retries are off");
        };
        assert_eq!(
            notice,
            "Ran into this error: Server error: 502.\n\nPlease retry if you think this is a \
             transient or recoverable error.",
            "the pre-BR-66 text, byte for byte"
        );
    }

    /// Vendor text already ends in a full stop, so the frame must not add a
    /// second one. Measured in the desktop app on a Claude Code turn against an
    /// unsupported model: `…then try again..`.
    #[test]
    fn vendor_text_that_already_ends_in_a_stop_does_not_get_a_second_one() {
        let config = MistakeConfig {
            provider_error_retries: 0,
            ..MistakeConfig::default()
        };
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::RequestFailed(
            "API Error: 400 Claude Code 2.1.235 does not support this model; version 2.1.251 or \
             newer is required. Run 'claude update', or update the Claude desktop app, then try \
             again."
                .to_string(),
        );

        let ProviderErrorAction::Stop { notice } =
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend)
        else {
            panic!("retries are off");
        };
        assert!(
            notice.contains("then try again.\n\n"),
            "one stop, not two: {notice}"
        );
        assert!(!notice.contains(".."), "{notice}");
    }

    /// The same measured failure as the test above, read for the other defect it
    /// carried. `does not support this model` is a 400, so
    /// `classify_provider_details` reads `InvalidRequest` and [`is_recoverable`]
    /// says false: Biorouter will not retry it, and neither should the user. The
    /// frame invited one anyway — in the paragraph directly beneath text that had
    /// just named the two things to run instead.
    #[test]
    fn a_rejection_no_retry_can_fix_does_not_invite_one() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::RequestFailed(
            "API Error: 400 Claude Code 2.1.235 does not support this model; version 2.1.251 or \
             newer is required."
                .to_string(),
        );
        assert!(!is_recoverable(&error), "the fixture must be fatal");

        let ProviderErrorAction::Stop { notice } =
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend)
        else {
            panic!("a fatal error ends the turn");
        };
        assert!(
            !notice.contains("Please retry"),
            "a turn that cannot be retried must not invite one: {notice}"
        );
        assert!(
            notice.contains("Retrying will not help"),
            "it should say so instead: {notice}"
        );
        // The vendor's own text, and its instructions, are still there in full.
        assert!(
            notice.contains("version 2.1.251 or newer is required."),
            "{notice}"
        );
    }

    /// T3-SH-4. A refused key is the fatal error a person CAN clear, and the
    /// notice said only that retrying would not help, while the chat went on
    /// sending the old key after it was replaced. It now says what to do, and
    /// that the chat reads the new key with its next message (the agent
    /// rebuilds its provider after the refusal).
    #[test]
    fn a_refused_key_says_how_to_get_the_chat_working_again() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::Authentication(
            "Authentication failed. Status: 401. Response: Invalid client id or secret".to_string(),
        );
        let ProviderErrorAction::Stop { notice } =
            tracker.observe_provider_error(&config, &error, RetryPoint::Resend)
        else {
            panic!("a refused key ends the turn");
        };
        assert!(notice.contains("Invalid client id or secret"), "{notice}");
        assert!(
            notice.contains("Retrying will not help until the key or sign-in is fixed"),
            "{notice}"
        );
        assert!(notice.contains("send your message again"), "{notice}");
        assert!(!notice.contains("Please retry"), "{notice}");
        // Every other fatal error keeps its own sentence.
        let ProviderErrorAction::Stop { notice } = tracker.observe_provider_error(
            &config,
            &ProviderError::RequestFailed("HTTP 404 model not found".to_string()),
            RetryPoint::Resend,
        ) else {
            panic!("fatal");
        };
        assert!(notice.contains("until its cause changes"), "{notice}");
    }

    /// The other branch, unchanged: a blip still invites the retry, and still
    /// reports the ones Biorouter already spent so the user is not told to retry
    /// a call it silently retried three times.
    #[test]
    fn a_transient_error_still_invites_a_retry_and_names_the_ones_already_spent() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();
        let error = ProviderError::ServerError("502".to_string());

        let mut notice = None;
        // Burn the budget, then read the notice the exhausted retry produces.
        for _ in 0..=config.provider_error_retries {
            if let ProviderErrorAction::Stop { notice: text } =
                tracker.observe_provider_error(&config, &error, RetryPoint::Resend)
            {
                notice = Some(text);
            }
        }
        let notice = notice.expect("the budget runs out and the turn stops");
        assert!(
            notice.contains("Please retry if you think this is a transient"),
            "{notice}"
        );
        assert!(
            notice.contains("Biorouter already retried it"),
            "the count survives on this branch: {notice}"
        );
    }

    #[test]
    fn end_sentence_only_supplies_a_stop_that_is_missing() {
        assert_eq!(end_sentence("Server error: 502"), "Server error: 502.");
        assert_eq!(end_sentence("try again."), "try again.");
        assert_eq!(end_sentence("what now?"), "what now?");
        assert_eq!(end_sentence("stop!"), "stop!");
        // Trailing whitespace is not an ending, and a stop inside a closing
        // quote or bracket still counts as one.
        assert_eq!(end_sentence("done.  "), "done.");
        assert_eq!(end_sentence("(see the log.)"), "(see the log.)");
        assert_eq!(end_sentence("he said \"no.\""), "he said \"no.\"");
        assert_eq!(end_sentence("a bare clause"), "a bare clause.");
        assert_eq!(end_sentence(""), "");
    }

    // ── BR-51: the streak now knows what kind of failures it is counting ──

    /// A run of flaky-environment failures must not be diagnosed as "your plan is
    /// wrong" — the model's plan may be fine and the world merely down.
    #[test]
    fn an_all_retryable_streak_is_named_as_such() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        let nudge = tracker
            .observe_tool_outcomes(
                &config,
                &[
                    failed_transiently("fetch"),
                    failed_transiently("fetch"),
                    failed_transiently("fetch"),
                ],
            )
            .expect("three failures nudge");

        assert!(tracker.streak_is_all_retryable());
        assert!(nudge.contains("'transient'"), "{nudge}");
        assert!(nudge.contains("retryable"), "{nudge}");
    }

    /// One hard failure in the run is enough: this is a real mistake streak.
    #[test]
    fn a_mixed_streak_is_not_retryable() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        let nudge = tracker
            .observe_tool_outcomes(
                &config,
                &[
                    failed_transiently("fetch"),
                    failed("shell"),
                    failed_transiently("fetch"),
                ],
            )
            .expect("three failures nudge");

        assert!(!tracker.streak_is_all_retryable());
        assert!(nudge.contains("not retryable"), "{nudge}");
    }

    /// A success clears the classes with the streak — the next run of failures
    /// must be diagnosed on its own evidence, not the last one's.
    #[test]
    fn a_success_clears_the_recorded_classes() {
        let config = MistakeConfig::default();
        let mut tracker = MistakeTracker::default();

        tracker.observe_tool_outcomes(&config, &[failed("shell"), succeeded("shell")]);
        assert!(!tracker.streak_is_all_retryable());

        let nudge = tracker
            .observe_tool_outcomes(
                &config,
                &[
                    failed_transiently("fetch"),
                    failed_transiently("fetch"),
                    failed_transiently("fetch"),
                ],
            )
            .expect("three fresh failures nudge");
        assert!(tracker.streak_is_all_retryable());
        assert!(!nudge.contains("'tool_failure'"), "{nudge}");
    }
}
