use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

use crate::conversation::message::{ActionRequired, ActionRequiredData, Message, MessageContent};

#[derive(Clone)]
pub(crate) struct OrdinaryElicitationCancellation {
    request: CancellationToken,
    call_lifetimes: Vec<CancellationToken>,
}

impl OrdinaryElicitationCancellation {
    pub(crate) fn new(request: CancellationToken, call_lifetimes: Vec<CancellationToken>) -> Self {
        Self {
            request,
            call_lifetimes,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.request.is_cancelled()
            || (!self.call_lifetimes.is_empty()
                && self
                    .call_lifetimes
                    .iter()
                    .all(CancellationToken::is_cancelled))
    }

    pub(crate) async fn cancelled(&self) {
        let calls = async {
            if self.call_lifetimes.is_empty() {
                std::future::pending::<()>().await;
            }
            for lifetime in &self.call_lifetimes {
                lifetime.cancelled().await;
            }
        };
        tokio::select! {
            _ = self.request.cancelled() => {}
            _ = calls => {}
        }
    }
}

/// What an extension asks the person, and what Biorouter adds about it.
pub(crate) struct ElicitationQuestion {
    pub message: String,
    pub schema: Value,
    /// The view to draw it from, if the built-in A2UI extension asks.
    pub surface: Option<Value>,
    /// The extension that asks, by the name Biorouter has it under.
    pub server: Option<String>,
}

impl ElicitationQuestion {
    fn new(message: String, schema: Value) -> Self {
        Self {
            message,
            schema,
            surface: None,
            server: None,
        }
    }
}

/// Nobody answered a question in its time.
#[derive(Debug, thiserror::Error)]
#[error("Timeout waiting for user response")]
pub(crate) struct NoAnswerInTime;

/// How long a question that ran out of time still waits for an answer already being stored.
const CLAIMED_ANSWER: Duration = Duration::from_secs(5);

/// How a question ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationOutcome {
    /// The person answered. MCP's `accept`.
    Answered(Value),
    /// The person passed on it, or wrote something else. MCP's `decline`.
    Skipped,
    /// Nobody was there to ask, or the call ended first. MCP's `cancel`.
    Nobody,
}

impl ElicitationOutcome {
    fn answer(&self) -> Option<&Value> {
        match self {
            Self::Answered(data) => Some(data),
            Self::Skipped | Self::Nobody => None,
        }
    }

    fn into_answer(self) -> Option<Value> {
        match self {
            Self::Answered(data) => Some(data),
            Self::Skipped | Self::Nobody => None,
        }
    }
}

impl From<Option<Value>> for ElicitationOutcome {
    fn from(data: Option<Value>) -> Self {
        data.map_or(Self::Nobody, Self::Answered)
    }
}

type OutcomeSender = tokio::sync::oneshot::Sender<ElicitationOutcome>;

struct PendingRequest {
    /// The session allowed to answer. An unattributed request starts as `None`
    /// and is bound to the first session that drains its unscoped card.
    session_id: Option<String>,
    /// Every way a question ends unparks the waiting tool call with a **model-visible** MCP
    /// action instead of leaving it to time out.
    response_tx: Option<OutcomeSender>,
    cancellation: Option<OrdinaryElicitationCancellation>,
    /// The form the request asked for, which every answer is checked against before it is
    /// delivered ([`crate::elicitation_answer`]).
    schema: Value,
    /// The view the question was drawn from, if Biorouter's own extension asked it.
    surface: Option<Value>,
}

impl PendingRequest {
    /// Whether an answer could still be delivered: not yet claimed, and not cancelled.
    fn is_waiting(&self) -> bool {
        self.response_tx.is_some()
            && !self
                .cancellation
                .as_ref()
                .is_some_and(OrdinaryElicitationCancellation::is_cancelled)
    }

    /// Why `answer` does not fit this request's form, asked only while it is still waiting,
    /// so an answer to a request that ended is unknown rather than invalid.
    fn answer_problem(&self, answer: Option<&Value>) -> Option<String> {
        if !self.is_waiting() {
            return None;
        }
        answer.and_then(|answer| crate::elicitation_answer::answer_problem(&self.schema, answer))
    }

    fn claim_sender(&mut self) -> Option<OutcomeSender> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(OrdinaryElicitationCancellation::is_cancelled)
        {
            if let Some(sender) = self.response_tx.take() {
                let _ = sender.send(ElicitationOutcome::Nobody);
            }
            return None;
        }
        self.response_tx.take()
    }
}

/// One delivery scope's request queue plus its wake-up.
///
/// `notify` is signalled (`notify_one`, which stores a permit when nobody is
/// parked yet) every time a message is pushed, so a consumer can *race* "an
/// elicitation arrived" against other work without holding a queue lock
/// across an await (#40). The tool call that raises an elicitation is itself
/// parked inside its batch until the request is answered or cancelled — a
/// consumer that only drained the queue after its tool stream yielded would
/// therefore never see the request before the elicitation timeout.
#[derive(Default)]
struct ScopeState {
    queue: std::sync::Mutex<VecDeque<Message>>,
    notify: tokio::sync::Notify,
}

impl ScopeState {
    fn push(&self, message: Message) {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(message);
        // `notify_one` stores a permit when nobody is waiting yet, so the
        // wake-up cannot be lost to a race with the consumer re-entering its
        // select loop.
        self.notify.notify_one();
    }

    fn drain(&self) -> Vec<Message> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect()
    }

    fn remove(&self, id: &str) {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|message| action_required_id(message).as_deref() != Some(id));
    }
}

struct PendingRequestRegistration<'a> {
    manager: &'a ActionRequiredManager,
    session_id: Option<&'a str>,
    id: &'a str,
}

impl Drop for PendingRequestRegistration<'_> {
    fn drop(&mut self) {
        self.manager
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(self.id);
        match self.session_id {
            Some(session_id) => self.manager.scope(session_id).remove(self.id),
            None => self.manager.unscoped.remove(self.id),
        }
    }
}

/// An answer that does not fit the form it answers. Nothing was delivered: the request is
/// still waiting, and the message says what to change.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidElicitationAnswer(pub String);

/// Why [`ActionRequiredManager::claim_ordinary_elicitation`] claimed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitationClaimRefusal {
    /// No live ordinary elicitation waits on that id in that session.
    Unknown,
    /// One does, and this answer does not fit its form. It is still waiting.
    Invalid(String),
}

enum ElicitationSender {
    Legacy {
        sender: OutcomeSender,
        schema: Value,
        surface: Option<Value>,
    },
    Pending(tokio::sync::oneshot::Sender<crate::pending_user_action::UserActionOutcome>),
}

/// Exclusive ownership of an exact-session ordinary input waiter. Dropping it
/// interrupts the waiter; it cannot resolve an approval or a credential ask.
pub struct OrdinaryElicitationClaim {
    session_id: String,
    sender: ElicitationSender,
}
impl OrdinaryElicitationClaim {
    pub(crate) fn pending(
        session_id: String,
        sender: tokio::sync::oneshot::Sender<crate::pending_user_action::UserActionOutcome>,
    ) -> Self {
        Self {
            session_id,
            sender: ElicitationSender::Pending(sender),
        }
    }
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn is_closed(&self) -> bool {
        match &self.sender {
            ElicitationSender::Legacy { sender, .. } => sender.is_closed(),
            ElicitationSender::Pending(sender) => sender.is_closed(),
        }
    }

    /// The answer in the words the person chose, for the chat to keep. Empty when they left every
    /// field blank.
    pub fn readable(&self, data: &Value) -> String {
        use biorouter_mcp::a2ui::answer;
        match &self.sender {
            ElicitationSender::Legacy {
                surface: Some(surface),
                ..
            } => {
                let asks = answer::plain(surface.as_array().map_or(&[], Vec::as_slice));
                let empty = serde_json::Map::new();
                answer::answer(&asks, data.as_object().unwrap_or(&empty))
            }
            ElicitationSender::Legacy { schema, .. } => {
                crate::elicitation_answer::readable(schema, data)
            }
            ElicitationSender::Pending(_) => {
                crate::elicitation_answer::readable(&Value::Null, data)
            }
        }
    }

    /// `None` says nobody was there. A person who passed on the question is [`Self::finish`]ed
    /// with [`ElicitationOutcome::Skipped`].
    pub fn deliver(self, data: Option<Value>) -> crate::pending_user_action::ResolveOutcome {
        self.finish(data.into())
    }

    pub fn finish(self, outcome: ElicitationOutcome) -> crate::pending_user_action::ResolveOutcome {
        use crate::pending_user_action::{ResolveOutcome, UserActionOutcome};
        let delivered = match self.sender {
            ElicitationSender::Legacy { sender, .. } => sender.send(outcome).is_ok(),
            ElicitationSender::Pending(sender) => sender
                .send(match outcome.into_answer() {
                    Some(data) => UserActionOutcome::Provided { data },
                    None => UserActionOutcome::Cancelled,
                })
                .is_ok(),
        };
        if delivered {
            ResolveOutcome::Delivered
        } else {
            ResolveOutcome::Unknown
        }
    }
}

pub struct ActionRequiredManager {
    pending: Arc<Mutex<HashMap<String, PendingRequest>>>,
    /// Request queues keyed by the originating session id. The manager is
    /// process-global, but delivery must not be: under the daemon, several
    /// sessions run their batch loops concurrently, and with a single shared
    /// queue ANOTHER session's loop could win the wake-up race, drain the
    /// request, and persist/yield the elicitation prompt under its own
    /// session id — leaking the prompt to the wrong session's UI (#40).
    /// Entries are never removed: a consumer may hold the scope's `Notify`
    /// across awaits, and replacing it would lose wake-ups. The map is
    /// bounded by the number of distinct sessions that raise or await an
    /// elicitation over the process lifetime, each entry a few hundred bytes.
    scoped: std::sync::Mutex<HashMap<String, Arc<ScopeState>>>,
    /// Requests whose originating session could not be determined (no
    /// in-flight tool call to attribute, or a shared pooled client running
    /// tool calls for several sessions at once). Deliverable by ANY session's
    /// loop — the pre-scoping behavior, kept as the fallback so such a
    /// request still surfaces somewhere instead of timing out silently.
    unscoped: ScopeState,
}

impl ActionRequiredManager {
    fn new() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            scoped: std::sync::Mutex::new(HashMap::new()),
            unscoped: ScopeState::default(),
        }
    }

    /// The (created-on-demand) scope for a session id.
    fn scope(&self, session_id: &str) -> Arc<ScopeState> {
        self.scoped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(session_id.to_string())
            .or_default()
            .clone()
    }

    pub fn global() -> &'static Self {
        static INSTANCE: once_cell::sync::Lazy<ActionRequiredManager> =
            once_cell::sync::Lazy::new(ActionRequiredManager::new);
        &INSTANCE
    }

    /// Queue a request card for `session_id`'s agent loop to drain, and wake it.
    ///
    /// The publication half of [`Self::request_and_wait`], split out so
    /// [`crate::pending_user_action`] can publish a card whose *resolution* it
    /// owns — a tool-permission approval, or a credential ask whose answer must
    /// never come back through the conversation transport at all.
    ///
    /// One queue, deliberately. This is the only wake seam an agent loop
    /// watches ([`Self::request_arrived`]) and the only drain that persists a
    /// request under the right session id; a second channel would make every
    /// loop race two notifies, which is the exact shape that turned #40 into a
    /// cross-session prompt leak.
    ///
    /// `None` queues it unscoped — deliverable by any session's loop — for the
    /// callers that genuinely cannot attribute the request.
    pub fn publish(&self, session_id: Option<&str>, message: Message) {
        match session_id {
            Some(session_id) => self.scope(session_id).push(message),
            None => self.unscoped.push(message),
        }
    }

    /// Park until the user answers (`Ok(Some(data))`), explicitly cancels
    /// (`Ok(None)`), the timeout elapses, or the channel dies.
    ///
    /// `session_id` is the delivery scope: the session whose agent loop may
    /// surface this request (#40). `None` queues it unscoped — deliverable by
    /// any session's loop — for the callers that genuinely cannot attribute
    /// the elicitation (see [`ActionRequiredManager::unscoped`]).
    pub async fn request_and_wait(
        &self,
        message: String,
        schema: Value,
        timeout_duration: Duration,
        session_id: Option<&str>,
    ) -> Result<Option<Value>> {
        let question = ElicitationQuestion::new(message, schema);
        self.request_and_wait_inner(question, timeout_duration, session_id, None)
            .await
            .map(ElicitationOutcome::into_answer)
    }

    pub(crate) async fn request_and_wait_cancellable(
        &self,
        question: ElicitationQuestion,
        timeout_duration: Duration,
        session_id: Option<&str>,
        cancellation: OrdinaryElicitationCancellation,
    ) -> Result<ElicitationOutcome> {
        self.request_and_wait_inner(question, timeout_duration, session_id, Some(cancellation))
            .await
    }

    async fn request_and_wait_inner(
        &self,
        question: ElicitationQuestion,
        timeout_duration: Duration,
        session_id: Option<&str>,
        cancellation: Option<OrdinaryElicitationCancellation>,
    ) -> Result<ElicitationOutcome> {
        // ⚠ The unbounded half of the same refusal `PendingUserActions::park`
        // makes. Any MCP server can reach here through `create_elicitation`, so
        // the set of calls that might ask a question is not enumerable — which
        // is precisely why the rule is about the CALLER's surface rather than a
        // list of tools.
        if crate::user_surface::no_human_surface() {
            return Ok(ElicitationOutcome::Nobody);
        }

        let id = Uuid::new_v4().to_string();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let pending_request = PendingRequest {
            session_id: session_id.map(str::to_string),
            response_tx: Some(tx),
            cancellation: cancellation.clone(),
            schema: question.schema.clone(),
            surface: question.surface.clone(),
        };

        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), pending_request);
        let _registration = PendingRequestRegistration {
            manager: self,
            session_id,
            id: &id,
        };

        let action_required_message =
            Message::assistant().with_content(MessageContent::ActionRequired(ActionRequired {
                data: ActionRequiredData::Elicitation {
                    id: id.clone(),
                    message: question.message,
                    requested_schema: question.schema,
                    surface: question.surface,
                    server: question.server,
                },
            }));

        self.publish(session_id, action_required_message);

        let response = async {
            match cancellation {
                Some(cancellation) => tokio::select! {
                    biased;
                    response = &mut rx => response,
                    _ = cancellation.cancelled() => {
                        if self.close_unclaimed(&id) {
                            Ok(ElicitationOutcome::Nobody)
                        } else {
                            // A response already owns the sender. Preserve that claim's
                            // result even if Stop arrives before its persistence/delivery.
                            rx.await
                        }
                    }
                },
                None => rx.await,
            }
        };
        tokio::pin!(response);
        let mut ended = timeout(timeout_duration, &mut response).await;
        // Whoever claimed the answer is storing it and the chat will show it, so the agent must get
        // it too. Taking the sender closes the question to any later claim.
        if ended.is_err() && !self.close_unclaimed(&id) {
            ended = timeout(CLAIMED_ANSWER, &mut response).await;
        }
        match ended {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(_)) => {
                warn!("Response channel closed for request: {}", id);
                Err(anyhow::anyhow!("Response channel closed"))
            }
            Err(_) => {
                warn!("Timeout waiting for response: {}", id);
                Err(NoAnswerInTime.into())
            }
        }
    }

    /// Take the sender of a question nobody has claimed. False if somebody has.
    fn close_unclaimed(&self, id: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(id)
            .is_some_and(|request| request.response_tx.take().is_some())
    }

    /// Resolves as soon as an elicitation request may be waiting for
    /// `session_id` — one queued in that session's scope or in the unscoped
    /// fallback (one wake per queued request; a wake whose queue was already
    /// drained by an unconditional [`Self::drain_requests`] is a harmless
    /// no-op for the caller). This is the seam that lets an agent loop whose
    /// entire tool batch is *parked on the elicitation itself* surface the
    /// request — and lets a headless run cancel it — instead of waiting out
    /// the elicitation timeout (#40). A request scoped to a DIFFERENT
    /// session never resolves this: only that session's own loop is woken,
    /// so a concurrent session cannot drain the prompt into its own UI. Does
    /// not consume the queue: pair with [`Self::drain_requests`].
    pub async fn request_arrived(&self, session_id: &str) {
        let scope = self.scope(session_id);
        tokio::select! {
            () = scope.notify.notified() => {}
            () = self.unscoped.notify.notified() => {}
        }
    }

    /// Remove and return every request currently deliverable to `session_id`:
    /// its own scope's queue plus the unscoped fallback. Requests scoped to
    /// other sessions are untouched — their queues (and armed notifies) stay
    /// intact for their own loops.
    pub fn drain_requests(&self, session_id: &str) -> Vec<Message> {
        let mut messages = self.scope(session_id).drain();
        let unscoped = self.unscoped.drain();
        if !unscoped.is_empty() {
            let ids: Vec<String> = unscoped.iter().filter_map(action_required_id).collect();
            {
                let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                for id in &ids {
                    if let Some(request) = pending.get_mut(id) {
                        if request.session_id.is_none() {
                            request.session_id = Some(session_id.to_string());
                        }
                    }
                }
            }
            for id in ids {
                crate::pending_user_action::PendingUserActions::global()
                    .claim_unscoped_for_session(&id, session_id);
            }
        }
        messages.extend(unscoped);
        messages
    }

    /// Remove and return the unscoped requests `matching` picks, in order,
    /// leaving every other one queued: the unscoped queue is shared by every
    /// test in the binary, so a test takes back only what it put there.
    #[cfg(test)]
    pub(crate) fn take_unscoped(&self, matching: impl Fn(&Message) -> bool) -> Vec<Message> {
        let mut queue = self
            .unscoped
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (taken, kept): (Vec<Message>, Vec<Message>) =
            queue.drain(..).partition(|message| matching(message));
        queue.extend(kept);
        taken
    }

    #[cfg(test)]
    pub(crate) fn has_unscoped_tool_confirmation(&self, expected_tool_name: &str) -> bool {
        self.unscoped
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|message| {
                message.content.iter().any(|content| {
                    matches!(
                        content,
                        MessageContent::ActionRequired(action)
                            if matches!(
                                &action.data,
                                crate::conversation::message::ActionRequiredData::ToolConfirmation {
                                    tool_name,
                                    ..
                                } if tool_name.as_str() == expected_tool_name
                            )
                    )
                })
            })
    }

    /// Whether `request_id` still waits for an answer. For a surface that drew the question and has
    /// to take it down when it ends without one.
    pub fn is_waiting(&self, request_id: &str) -> bool {
        let ordinary = {
            let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.get(request_id).map(PendingRequest::is_waiting)
        };
        ordinary.unwrap_or_else(|| {
            crate::pending_user_action::PendingUserActions::global().is_pending(request_id)
        })
    }

    /// Claim exactly once before persisting an answer, without holding a mutex
    /// during persistence or acquiring the agent's active-turn lock.
    ///
    /// `answer` is what the claim will deliver: `Some(data)` is checked against the request's
    /// form before anything is claimed, so an answer that does not fit is refused with the
    /// request still waiting ([`ElicitationClaimRefusal::Invalid`]); `None` is a cancellation,
    /// which always fits. Deliver the same `answer` through the claim.
    pub fn claim_ordinary_elicitation(
        &self,
        session_id: &str,
        request_id: &str,
        answer: Option<&Value>,
    ) -> Result<OrdinaryElicitationClaim, ElicitationClaimRefusal> {
        let sender = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            match pending.get_mut(request_id) {
                Some(request) if request.session_id.as_deref() == Some(session_id) => {
                    if let Some(problem) = request.answer_problem(answer) {
                        return Err(ElicitationClaimRefusal::Invalid(problem));
                    }
                    let sender = request
                        .claim_sender()
                        .ok_or(ElicitationClaimRefusal::Unknown)?;
                    Some(ElicitationSender::Legacy {
                        sender,
                        schema: request.schema.clone(),
                        surface: request.surface.clone(),
                    })
                }
                Some(_) => return Err(ElicitationClaimRefusal::Unknown),
                None => None,
            }
        };
        match sender {
            Some(sender) => Ok(OrdinaryElicitationClaim {
                session_id: session_id.into(),
                sender,
            }),
            None => crate::pending_user_action::PendingUserActions::global()
                .claim_elicitation_in_session(session_id, request_id, answer),
        }
    }

    /// Claim and deliver in one step. An answer that does not fit the request's form is
    /// [`crate::pending_user_action::ResolveOutcome::Rejected`], and the request keeps waiting.
    pub fn resolve_ordinary_elicitation(
        &self,
        session_id: &str,
        request_id: &str,
        data: Option<Value>,
    ) -> crate::pending_user_action::ResolveOutcome {
        use crate::pending_user_action::ResolveOutcome;
        match self.claim_ordinary_elicitation(session_id, request_id, data.as_ref()) {
            Ok(claim) => claim.deliver(data),
            Err(ElicitationClaimRefusal::Unknown) => ResolveOutcome::Unknown,
            Err(ElicitationClaimRefusal::Invalid(_)) => ResolveOutcome::Rejected,
        }
    }

    pub async fn submit_response(
        &self,
        session_id: &str,
        request_id: String,
        user_data: Value,
    ) -> Result<()> {
        self.deliver(
            session_id,
            request_id,
            ElicitationOutcome::Answered(user_data),
        )
        .await
    }

    /// Nobody was there to answer: the MCP client maps it to
    /// `ElicitationAction::Cancel` — a model-visible outcome, unlike letting
    /// the request sit until its timeout. Used by unattended runs
    /// (non-interactive / no TTY) that can never collect the input (#40).
    pub async fn submit_cancellation(&self, session_id: &str, request_id: String) -> Result<()> {
        self.deliver(session_id, request_id, ElicitationOutcome::Nobody)
            .await
    }

    /// The person passed on the question, or wrote something else instead:
    /// `ElicitationAction::Decline`.
    pub async fn submit_decline(&self, session_id: &str, request_id: String) -> Result<()> {
        self.deliver(session_id, request_id, ElicitationOutcome::Skipped)
            .await
    }

    async fn deliver(
        &self,
        session_id: &str,
        request_id: String,
        outcome: ElicitationOutcome,
    ) -> Result<()> {
        let sender = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            match pending.get_mut(&request_id) {
                Some(request) if request.session_id.as_deref() == Some(session_id) => {
                    // Checked before the sender is taken, so a refused answer leaves the
                    // request waiting for a valid one.
                    if let Some(problem) = request.answer_problem(outcome.answer()) {
                        return Err(InvalidElicitationAnswer(problem).into());
                    }
                    request.claim_sender()
                }
                _ => None,
            }
        };
        // #107: an elicitation parked through `pending_user_action` is not in
        // this map — its rendezvous lives in that registry so a bridged call,
        // which has no `Agent` and no `McpClient`, can raise one. The existing
        // routes and the CLI answer both kinds through this one function, so
        // the fallthrough is what stops the newer mechanism needing a second
        // route that a client would have to know to choose between.
        let Some(tx) = sender else {
            use crate::pending_user_action::{
                PendingUserActions, ResolveOutcome, UserActionOutcome,
            };
            if let Some(problem) = outcome.answer().and_then(|answer| {
                PendingUserActions::global().elicitation_answer_problem(
                    session_id,
                    &request_id,
                    answer,
                )
            }) {
                return Err(InvalidElicitationAnswer(problem).into());
            }
            let relayed = match outcome.into_answer() {
                Some(data) => UserActionOutcome::Provided { data },
                None => UserActionOutcome::Cancelled,
            };
            // ⚠ `unproven()`, and the arm below is not dead code. This relay
            // only ever carries `Provided`/`Cancelled`, neither of which trips
            // the gate — but it is reachable from any user message carrying an
            // elicitation response, INCLUDING one typed into an app page, so
            // the honest word here is the one that assumes nothing.
            return match PendingUserActions::global().resolve_in_session(
                session_id,
                &request_id,
                relayed,
                crate::pending_user_action::DecisionAuthority::unproven(),
            ) {
                ResolveOutcome::Delivered => Ok(()),
                ResolveOutcome::Rejected => Err(anyhow::anyhow!(
                    "Request {} does not accept that answer",
                    request_id
                )),
                ResolveOutcome::Unproven => Err(anyhow::anyhow!(
                    "Request {request_id} needs a person's approval"
                )),
                ResolveOutcome::Unknown => Err(anyhow::anyhow!("Request not found")),
            };
        };

        if tx.send(outcome).is_err() {
            warn!("Failed to send response through oneshot channel");
        }

        Ok(())
    }
}

fn action_required_id(message: &Message) -> Option<String> {
    message.content.iter().find_map(|content| match content {
        MessageContent::ActionRequired(action) => match &action.data {
            ActionRequiredData::ToolConfirmation { id, .. }
            | ActionRequiredData::Elicitation { id, .. }
            | ActionRequiredData::SecretRequest { id, .. }
            | ActionRequiredData::CrewStep { id, .. }
            | ActionRequiredData::ModelStep { id, .. } => Some(id.clone()),
            ActionRequiredData::ElicitationResponse { .. } => None,
        },
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Extract the elicitation id a request message carries.
    fn elicitation_id(message: &Message) -> Option<String> {
        message.content.iter().find_map(|content| match content {
            MessageContent::ActionRequired(action) => match &action.data {
                ActionRequiredData::Elicitation { id, .. } => Some(id.clone()),
                _ => None,
            },
            _ => None,
        })
    }

    /// Poll the manager until the request queued for `session_id` is
    /// drainable, and return the id it was minted with. The enqueue happens
    /// inside a spawned `request_and_wait`, so the first drain can race it.
    async fn next_request_id(manager: &ActionRequiredManager, session_id: &str) -> String {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(id) = manager
                    .drain_requests(session_id)
                    .iter()
                    .find_map(elicitation_id)
                {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("an elicitation request message")
    }

    #[tokio::test]
    async fn submit_response_unparks_with_the_data() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(5),
                        Some("sess-1"),
                    )
                    .await
            })
        };
        let id = next_request_id(&manager, "sess-1").await;
        manager
            .submit_response("sess-1", id, serde_json::json!({"name": "ada"}))
            .await
            .unwrap();
        let outcome = waiter.await.unwrap().unwrap();
        assert_eq!(outcome, Some(serde_json::json!({"name": "ada"})));
    }

    /// #40: a cancellation unparks the waiter with `Ok(None)` — the outcome
    /// the MCP client maps to `ElicitationAction::Cancel`, so an unattended
    /// run resolves the tool call visibly instead of stalling to timeout.
    #[tokio::test]
    async fn submit_cancellation_unparks_with_none() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(5),
                        Some("sess-1"),
                    )
                    .await
            })
        };
        let id = next_request_id(&manager, "sess-1").await;
        manager.submit_cancellation("sess-1", id).await.unwrap();
        let outcome = waiter.await.unwrap().unwrap();
        assert_eq!(outcome, None, "cancellation must be Ok(None), not an error");
    }

    /// Passing on a question is not the same as nobody being there: the extension is told
    /// `decline` for one and `cancel` for the other.
    #[tokio::test]
    async fn a_question_says_how_it_ended_and_who_asked_it() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        for (skipped, expected) in [
            (true, ElicitationOutcome::Skipped),
            (false, ElicitationOutcome::Nobody),
        ] {
            let waiter = {
                let manager = manager.clone();
                tokio::spawn(async move {
                    let question = ElicitationQuestion {
                        message: "Which arm?".into(),
                        schema: serde_json::json!({}),
                        surface: Some(serde_json::json!([])),
                        server: Some("a2ui".into()),
                    };
                    let stop = OrdinaryElicitationCancellation::new(Default::default(), vec![]);
                    manager
                        .request_and_wait_cancellable(
                            question,
                            Duration::from_secs(5),
                            Some("sess-1"),
                            stop,
                        )
                        .await
                })
            };
            manager.request_arrived("sess-1").await;
            let asked = manager.drain_requests("sess-1").pop().unwrap();
            let id = elicitation_id(&asked).unwrap();
            let stored = serde_json::to_value(&asked.content[0]).unwrap();
            assert_eq!(stored["data"]["server"], "a2ui");
            assert_eq!(stored["data"]["surface"], serde_json::json!([]));
            if skipped {
                manager.submit_decline("sess-1", id).await.unwrap();
            } else {
                manager.submit_cancellation("sess-1", id).await.unwrap();
            }
            assert_eq!(waiter.await.unwrap().unwrap(), expected);
        }
    }

    /// #40: `request_arrived` must resolve — and the cancel must land — while
    /// the requesting tool call is still parked in `request_and_wait`, i.e.
    /// WITHOUT any other event feeding the consumer. The generous
    /// `request_and_wait` timeout stands in for the production 300 s one: if
    /// the wake-up depended on the waiter finishing first, the short
    /// `timeout()`s here would fire long before it, failing the test.
    #[tokio::test]
    async fn request_arrived_wakes_and_cancel_resolves_while_the_tool_is_parked() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(300),
                        Some("sess-1"),
                    )
                    .await
            })
        };
        // The notify must fire from the request itself — nobody has consumed
        // the queue and no other stream item will ever arrive.
        timeout(Duration::from_secs(2), manager.request_arrived("sess-1"))
            .await
            .expect("request_arrived must wake without another stream item");
        let id = timeout(Duration::from_secs(2), next_request_id(&manager, "sess-1"))
            .await
            .expect("the queued request must be drainable after the wake");
        manager.submit_cancellation("sess-1", id).await.unwrap();
        let outcome = timeout(Duration::from_secs(2), waiter)
            .await
            .expect("cancel must unpark the waiter promptly, not at its timeout")
            .unwrap()
            .unwrap();
        assert_eq!(outcome, None, "cancellation resolves as Ok(None)");
    }

    /// #40 round 3: the manager is process-global, so with concurrent daemon
    /// sessions a request scoped to session B must NEVER wake or be drained
    /// by session A's loop — that is exactly the leak where B's elicitation
    /// prompt was persisted and yielded under A's session id.
    #[tokio::test]
    async fn scoped_request_never_wakes_or_drains_a_foreign_session() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need B's input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(300),
                        Some("sess-b"),
                    )
                    .await
            })
        };

        // B's own loop is woken...
        timeout(Duration::from_secs(2), manager.request_arrived("sess-b"))
            .await
            .expect("the owning session must be woken");
        // ...while A's is not (its scope and the unscoped fallback are both
        // empty, so this must still be parked when the timeout fires)...
        assert!(
            timeout(
                Duration::from_millis(200),
                manager.request_arrived("sess-a")
            )
            .await
            .is_err(),
            "a foreign session must not be woken by B's request"
        );
        // ...and even an unconditional drain by A returns nothing.
        assert!(
            manager.drain_requests("sess-a").is_empty(),
            "a foreign session must not drain B's request"
        );

        // B's request is still intact for B, and the cancel path works.
        let id = next_request_id(&manager, "sess-b").await;
        manager.submit_cancellation("sess-b", id).await.unwrap();
        let outcome = timeout(Duration::from_secs(2), waiter)
            .await
            .expect("cancel must unpark the waiter")
            .unwrap()
            .unwrap();
        assert_eq!(outcome, None);
    }

    /// An UNSCOPED request (no attributable session) keeps the pre-scoping
    /// behavior: any session's loop is woken and may drain it, so it still
    /// surfaces somewhere instead of silently timing out.
    #[tokio::test]
    async fn unscoped_request_wakes_and_drains_for_any_session() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let _waiter = {
            let manager = manager.clone();
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need someone's input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(300),
                        None,
                    )
                    .await
            })
        };

        timeout(Duration::from_secs(2), manager.request_arrived("any-sess"))
            .await
            .expect("an unscoped request must wake any session's loop");
        let id = next_request_id(&manager, "any-sess").await;
        manager.submit_cancellation("any-sess", id).await.unwrap();
    }

    #[tokio::test]
    async fn delivering_to_an_unknown_id_errors() {
        let manager = ActionRequiredManager::new();
        assert!(manager
            .submit_cancellation("sess-1", "no-such-request".to_string())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn foreign_response_is_indistinguishable_and_leaves_the_waiter_parked() {
        let manager = std::sync::Arc::new(ActionRequiredManager::new());
        let waiter = {
            let manager = Arc::clone(&manager);
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Need owner's input".to_string(),
                        serde_json::json!({}),
                        Duration::from_secs(5),
                        Some("sess-owner"),
                    )
                    .await
            })
        };
        let id = next_request_id(&manager, "sess-owner").await;

        let foreign = manager
            .submit_response(
                "sess-foreign",
                id.clone(),
                serde_json::json!({"wrong": true}),
            )
            .await
            .expect_err("a foreign session must not resolve the request")
            .to_string();
        let unknown = manager
            .submit_response(
                "sess-foreign",
                "no-such-request".to_string(),
                serde_json::json!({"wrong": true}),
            )
            .await
            .expect_err("an unknown id must stay unknown")
            .to_string();
        assert_eq!(foreign, unknown, "scope mismatches must not reveal the id");

        manager
            .submit_response("sess-owner", id, serde_json::json!({"right": true}))
            .await
            .expect("the owning session still resolves the parked waiter");
        assert_eq!(
            waiter.await.unwrap().unwrap(),
            Some(serde_json::json!({"right": true}))
        );
    }

    fn spawn_ordinary_waiter(
        manager: &Arc<ActionRequiredManager>,
        session_id: &'static str,
    ) -> tokio::task::JoinHandle<Result<Option<Value>>> {
        let manager = Arc::clone(manager);
        tokio::spawn(async move {
            manager
                .request_and_wait(
                    "Synthetic cohort?".into(),
                    serde_json::json!({"type":"object"}),
                    Duration::from_secs(30),
                    Some(session_id),
                )
                .await
        })
    }

    /// The answer is checked at resolution, through both doors: a value outside a field's
    /// choices or a field the form never asked for is refused with the request still waiting,
    /// and a fitting answer then delivers.
    #[tokio::test]
    async fn an_answer_that_does_not_fit_the_form_is_refused_and_the_request_keeps_waiting() {
        let manager = Arc::new(ActionRequiredManager::new());
        let session_id = "validated-answer";
        let waiter = {
            let manager = Arc::clone(&manager);
            tokio::spawn(async move {
                manager
                    .request_and_wait(
                        "Which cohort?".into(),
                        serde_json::json!({
                            "type": "object",
                            "properties": { "cohort": { "type": "string", "enum": ["discovery", "replication"] } },
                            "required": ["cohort"]
                        }),
                        Duration::from_secs(30),
                        Some(session_id),
                    )
                    .await
            })
        };
        let id = next_request_id(&manager, session_id).await;

        let outside = serde_json::json!({ "cohort": "everyone" });
        let refused = manager
            .submit_response(session_id, id.clone(), outside.clone())
            .await
            .expect_err("a value outside the choices is refused");
        assert_eq!(
            refused.downcast_ref::<InvalidElicitationAnswer>(),
            Some(&InvalidElicitationAnswer(
                "'cohort' must be one of: discovery, replication.".into()
            ))
        );
        assert_eq!(
            manager
                .claim_ordinary_elicitation(
                    session_id,
                    &id,
                    Some(&serde_json::json!({ "cohort": "discovery", "admin": true }))
                )
                .err(),
            Some(ElicitationClaimRefusal::Invalid(
                "'admin' is not a field this request asked for.".into()
            ))
        );
        assert_eq!(
            manager.resolve_ordinary_elicitation(session_id, &id, Some(outside)),
            crate::pending_user_action::ResolveOutcome::Rejected
        );
        // Another session learns nothing about the form: its answer is simply unknown.
        assert_eq!(
            manager
                .claim_ordinary_elicitation("someone-else", &id, Some(&serde_json::json!({})))
                .err(),
            Some(ElicitationClaimRefusal::Unknown)
        );
        assert!(
            !waiter.is_finished(),
            "a refused answer leaves the request waiting"
        );

        let fitting = serde_json::json!({ "cohort": "replication" });
        manager
            .submit_response(session_id, id, fitting.clone())
            .await
            .expect("a fitting answer delivers");
        assert_eq!(
            timeout(Duration::from_secs(5), waiter)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            Some(fitting)
        );
    }

    #[tokio::test]
    async fn elicitation_dropped_waiter_removes_an_undrained_card() {
        let manager = Arc::new(ActionRequiredManager::new());
        let session_id = "dropped-undrained";
        let waiter = spawn_ordinary_waiter(&manager, session_id);
        timeout(Duration::from_secs(5), manager.request_arrived(session_id))
            .await
            .expect("the ordinary card is queued");
        let id = manager
            .pending
            .lock()
            .unwrap()
            .keys()
            .next()
            .cloned()
            .expect("the queued card has a pending waiter");

        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());

        let entry_removed = !manager.pending.lock().unwrap().contains_key(&id);
        let unclaimable = manager
            .claim_ordinary_elicitation(session_id, &id, None)
            .is_err();
        let queue_empty = manager.drain_requests(session_id).is_empty();
        assert_eq!(
            (entry_removed, unclaimable, queue_empty),
            (true, true, true),
            "abandoning a waiter must remove its sender and queued card"
        );
    }

    #[tokio::test]
    async fn elicitation_dropped_waiter_removes_an_already_drained_request() {
        let manager = Arc::new(ActionRequiredManager::new());
        let session_id = "dropped-drained";
        let waiter = spawn_ordinary_waiter(&manager, session_id);
        let id = next_request_id(&manager, session_id).await;

        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());

        let entry_removed = !manager.pending.lock().unwrap().contains_key(&id);
        let unclaimable = manager
            .claim_ordinary_elicitation(session_id, &id, None)
            .is_err();
        assert_eq!(
            (entry_removed, unclaimable),
            (true, true),
            "a displayed card must stop accepting answers when its waiter is abandoned"
        );
        assert!(manager.drain_requests(session_id).is_empty());
    }

    #[tokio::test]
    async fn elicitation_dropped_waiter_keeps_other_live_requests_deliverable() {
        let manager = Arc::new(ActionRequiredManager::new());
        let abandoned = spawn_ordinary_waiter(&manager, "surviving-same-session");
        let abandoned_id = next_request_id(&manager, "surviving-same-session").await;
        let same_session = spawn_ordinary_waiter(&manager, "surviving-same-session");
        let other_session = spawn_ordinary_waiter(&manager, "surviving-other-session");
        let same_id = next_request_id(&manager, "surviving-same-session").await;
        let other_id = next_request_id(&manager, "surviving-other-session").await;
        assert_ne!(same_id, abandoned_id);

        abandoned.abort();
        assert!(abandoned.await.unwrap_err().is_cancelled());

        let same_data = serde_json::json!({"cohort":"same-session"});
        let other_data = serde_json::json!({"cohort":"other-session"});
        manager
            .submit_response("surviving-same-session", same_id, same_data.clone())
            .await
            .expect("the other request in the same session stays live");
        manager
            .submit_response("surviving-other-session", other_id, other_data.clone())
            .await
            .expect("the other session's request stays live");
        assert_eq!(
            timeout(Duration::from_secs(5), same_session)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            Some(same_data)
        );
        assert_eq!(
            timeout(Duration::from_secs(5), other_session)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            Some(other_data)
        );
        assert!(manager.drain_requests("surviving-same-session").is_empty());
        assert!(manager.drain_requests("surviving-other-session").is_empty());
    }
}
