//! BR-71 §4.2: THE turn runner.
//!
//! Design §4.2 asks for a turn that can run "server-side with no attached HTTP
//! response", and for `/reply` to become "detached turn + a subscription".
//! This module is the first half; `routes/reply.rs` (Task 8) is the second.
//! Everything a turn owns lives here — the per-session turn lock, the
//! interactive-turn guard, `get_agent`, `agent.reply(...)`, consuming the
//! `AgentEvent` stream, tool telemetry, terminal-reason classification, the
//! best-effort session rename, session-completion metrics, and the
//! authoritative end-of-turn token read (BR-52). Everything a *request* owns
//! (SSE framing, delta coalescing, heartbeats, the JoinError envelope) stays in
//! the handler.
//!
//! Every event the turn produces is published to the session bus, so a client
//! that started the turn and an observer that did not see byte-identical
//! frames. That equality is the design's actual goal, and it is now structural
//! rather than maintained by hand across two loops.
//!
//! **With one exception, and Task 7 should know about it before it starts.**
//! The bus carries no per-frame token state. `/reply` seeds a running
//! `TokenState` from the session (`TokenState::from(&session)`), folds every
//! `AgentEvent::TokenUsage` into it, and attaches a clone to every `Message`,
//! `UpdateConversation` and `Finish` frame it emits — `MessageEvent` has no
//! `TokenUsage` variant at all, so that fold is the only way the value reaches
//! a client. This runner does not fold: it republishes `TokenUsage` raw, like
//! every other `AgentEvent`, because reordering or rewriting frames here is
//! forbidden for the reasons in [`run_turn`]'s stated non-goal 2. A bus
//! consumer therefore has to do the accumulation itself, *and* seed it from the
//! store when it attaches mid-turn. For `token_state` specifically the
//! equality above is still maintained by hand — just in one mapper instead of
//! two loops.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use biorouter::agents::{AgentEvent, SessionConfig};
use biorouter::conversation::message::Message;
use biorouter::conversation::Conversation;
use biorouter::session_events::{self, SessionBusEvent};
use futures::{FutureExt, StreamExt};
use tokio_util::sync::CancellationToken;

use crate::routes::reply::{get_token_state, track_tool_telemetry, TurnErrorScope};
use crate::state::AppState;

#[derive(Debug, thiserror::Error)]
pub enum TurnStartError {
    #[error("a turn is already in flight for this session (running turn {running_turn_id})")]
    TurnInFlight {
        running_turn_id: String,
        /// BR-62: true when the caller re-sent the SAME idempotency key — "your
        /// turn is still running", not "someone else is in the way".
        duplicate: bool,
    },
}

/// What kind of turn this is, which is also its `session_type` telemetry
/// dimension.
///
/// An enum rather than the `&'static str` an earlier revision carried. That
/// string is written verbatim into `session_type` on three counters, and under
/// `#[derive(Default)]` its default is `""` — so one forgotten field in Task 8's
/// `TurnExtras` literal would start a `session_completions{session_type=""}`
/// series while draining the `session_type="app"` one it was meant to preserve,
/// silently and at exactly the moment the whole hot path moves onto this runner.
/// A type with no meaningless value cannot express that mistake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TurnKind {
    /// A turn driven by an interactive `/reply` request. The default,
    /// deliberately: it is what the counters already report, so a caller that
    /// omits the field lands on the existing series rather than inventing one.
    #[default]
    Interactive,
    /// A turn injected by BR-71 workspace control (`workspace_send_prompt`).
    Workspace,
}

impl TurnKind {
    /// The `session_type` label. `"app"` is the exact string `/reply` has always
    /// reported; changing it would split every existing dashboard's series.
    pub(crate) fn session_type(self) -> &'static str {
        match self {
            TurnKind::Interactive => "app",
            TurnKind::Workspace => "workspace",
        }
    }
}

/// Everything a turn needs that is not the session id or the user's message.
/// A struct rather than eight positional arguments because `/reply` supplies
/// four of these and an injected turn supplies none.
#[derive(Debug, Default)]
pub struct TurnExtras {
    /// BR-62 turn idempotency key (the client's `turn_id`). `None` for injected
    /// turns: two keyless turns are two turns, which is correct there.
    pub idempotency_key: Option<String>,
    /// The conversation this turn should START from — **already stored**.
    ///
    /// `Option<Conversation>`, NOT `Option<Vec<Message>>`. It is a *seed*, not a
    /// write to perform, and the type says so: it is the `Ok` value of
    /// `apply_client_writeback` (`reply.rs`), i.e. what the store holds
    /// after `/reply` has already validated and applied the client's copy.
    /// `None` means "read the session" — every caller except `/reply` passes
    /// `None`, because none of them has a client prefix.
    ///
    /// ⚠ **The whole-history rewrite does NOT move into `run_turn`.** An earlier
    /// revision of this plan said it did, quoting a `replace_conversation` call
    /// in the `/reply` handler. That call no longer exists: `306552fd
    /// fix(server): refuse a stale conversation_so_far instead of storing it`
    /// (#51 W5) replaced it with `apply_client_writeback`, a **pre-spawn
    /// precondition with an HTTP status code** — it reads a paired snapshot
    /// (`snapshot_for_rewrite`), computes `unacknowledged_stored_ids`, returns
    /// 409 `conversation_out_of_date` if the client's copy would delete a stored
    /// row, and otherwise writes through `replace_conversation_preserving_tail`,
    /// never through `replace_conversation`.
    ///
    /// A detached runner structurally cannot express that: it has no status code
    /// to refuse with, and `SessionManager::replace_conversation` is now
    /// documented as **the NAMED EXCEPTION**, correct only for a caller that
    /// owns the whole history — `/clear` and the import/copy/diverge paths.
    /// Calling it here, on a LIVE session, from a detached task, reintroduces
    /// exactly the tail-destroying bug #51 shipped a fix for. So the write stays
    /// in `/reply` (Task 8), above the range Task 8 replaces, and hands its
    /// result here as a seed.
    pub conversation_so_far: Option<Conversation>,
    /// `Option<ReasoningEffort>`, NOT `Option<String>`. It is copied verbatim
    /// from `ChatRequest.reasoning_effort` into `SessionConfig.reasoning_effort`,
    /// and both are `Option<biorouter::agents::ReasoningEffort>` — a fieldless
    /// enum (`Quick | Normal | Deep`) that derives `Clone, Copy`. Declaring it
    /// as a `String` is an E0308 in BOTH directions: at the `SessionConfig`
    /// literal below and at Task 8's `TurnExtras` construction.
    pub reasoning_effort: Option<biorouter::agents::ReasoningEffort>,
    /// Register in the `active_work` registry (the issue's binding table asks
    /// for this on workspace-spawned work). `/reply` passes `false` — an
    /// interactive turn is already visible as a turn.
    pub register_active_work: bool,
    /// What kind of turn this is; supplies the `session_type` telemetry label.
    pub kind: TurnKind,
    /// The turn was started by a caller that can reach only public work, so it
    /// may run only as a public one (issue #56). `start_detached_turn` has
    /// checked that already; this carries the limit to `Agent::reply`, which
    /// asks again as it samples the model, so a model switched in between ends
    /// the turn before anything is sent. `false` for a turn a person starts.
    pub public_only: bool,
}

pub struct TurnRequest {
    pub session_id: String,
    pub user_message: Message,
    pub extras: TurnExtras,
}

impl TurnRequest {
    pub fn new(session_id: String, user_message: Message) -> Self {
        Self {
            session_id,
            user_message,
            extras: TurnExtras {
                register_active_work: true,
                kind: TurnKind::Workspace,
                ..TurnExtras::default()
            },
        }
    }

    pub fn with_idempotency_key(mut self, key: Option<String>) -> Self {
        self.extras.idempotency_key = key;
        self
    }

    pub fn with_extras(mut self, extras: TurnExtras) -> Self {
        self.extras = extras;
        self
    }
}

/// A turn that has been accepted and is now running on its own task.
#[derive(Debug)]
pub struct StartedTurn {
    /// The server-assigned turn id, also carried by this turn's
    /// `SessionBusEvent::TurnStarted` so a consumer can correlate lifecycles.
    pub turn_id: String,
    /// The session's event stream, subscribed **before** the turn task was
    /// spawned — so it cannot have missed a frame.
    ///
    /// Handing the subscription back rather than letting the caller open its
    /// own is what makes the lost-event race unrepresentable; see
    /// [`start_turn`]. A caller that genuinely does not want the events just
    /// drops it, which reclaims the ring exactly as any other observer's exit
    /// would.
    pub events: session_events::Subscription,
}

/// Acquire the session's turn lock, subscribe, and spawn the turn. Returns
/// immediately with the turn's id and a subscription carrying every event it
/// will produce. The user message is stamped/persisted by the agent's own reply
/// path — this function persists nothing itself.
///
/// **The subscription is opened here, not by the caller, and that is
/// load-bearing.** `session_events::publish` is a pure lookup and a no-op when
/// the session has no ring; `subscribe` is the only thing that creates one. The
/// obvious caller shape — take the id back, then subscribe — therefore loses
/// `TurnStarted`, and on a turn that fails in microseconds loses the terminal
/// too, after which the caller blocks forever on a `recv()` for events that
/// were dropped on the floor. The daemon runs a multi-thread runtime, so the
/// spawned task really can get there first. Returning the subscription removes
/// the window instead of documenting it.
///
/// Callers that spawn [`run_turn`] themselves must subscribe before spawning,
/// not after. Panic supervision is part of `run_turn` itself.
pub async fn start_turn(
    state: Arc<AppState>,
    request: TurnRequest,
) -> Result<StartedTurn, TurnStartError> {
    let cancel_token = CancellationToken::new();
    let turn_guard = state
        .try_begin_turn_idempotent(
            &request.session_id,
            cancel_token.clone(),
            request.extras.idempotency_key.clone(),
        )
        .map_err(|conflict| TurnStartError::TurnInFlight {
            running_turn_id: conflict.running_turn_id,
            duplicate: conflict.duplicate,
        })?;
    let turn_id = turn_guard.turn_id().to_string();

    // Before the spawn, never after it.
    let events = session_events::subscribe(&request.session_id);

    tokio::spawn(biorouter::native_client::carry(run_turn(
        state,
        request,
        turn_guard,
        cancel_token,
    )));
    Ok(StartedTurn { turn_id, events })
}

const TURN_OUTCOME_NONE: u8 = 0;
const TURN_OUTCOME_STOP: u8 = 1;
const TURN_OUTCOME_CANCELLED: u8 = 2;
const TURN_TERMINAL_PUBLISHED: u8 = 3;

/// Run a turn and publish a terminal event on its behalf if it dies without one.
///
/// `run_turn_body` publishes `TurnStarted` before any fallible work. Let a panic
/// escape its task and a turn that panics anywhere afterwards publishes a start
/// and then nothing,
/// forever — "one terminal event per turn, always" becomes zero, and every
/// observer (Task 7's watcher, Task 14's `wait:"final_message"`) blocks on a
/// frame that never comes.
///
/// The turn guard is deliberately owned outside the future being caught. If the
/// guard unwound with `turn`, another turn could acquire the session and publish
/// `TurnStarted` before this function published the old turn's `TurnError`.
/// Terminal events do not carry a turn id, so that interleaving is
/// indistinguishable from the new turn failing.
///
/// Once an exact child outcome exists, a later teardown panic must preserve it:
/// the supervisor supplies only the missing clean finish frame in that case.
async fn supervise_turn<F>(
    session_id: String,
    _turn_guard: crate::state::TurnGuard,
    outcome: Arc<AtomicU8>,
    turn: F,
) where
    F: std::future::Future<Output = ()> + Send,
{
    if std::panic::AssertUnwindSafe(turn)
        .catch_unwind()
        .await
        .is_err()
    {
        tracing::error!("turn: task terminated unexpectedly");
        let recorded_outcome = outcome.load(Ordering::Acquire);
        match recorded_outcome {
            TURN_OUTCOME_STOP | TURN_OUTCOME_CANCELLED => {
                session_events::publish(
                    &session_id,
                    SessionBusEvent::TurnFinished {
                        reason: if recorded_outcome == TURN_OUTCOME_CANCELLED {
                            "cancelled".into()
                        } else {
                            "stop".into()
                        },
                        token_state: None,
                    },
                );
            }
            TURN_TERMINAL_PUBLISHED => {}
            _ => {
                biorouter::agents::subagent_handle::record_child_turn_terminal(
                    &session_id,
                    biorouter::agents::SubagentResult::from_error(
                        "Child turn terminated unexpectedly before it could publish a result",
                    ),
                );
                publish_turn_error(
                    &session_id,
                    "The model turn ended unexpectedly. Please retry.".to_string(),
                    "internal_error",
                    TurnErrorScope::Internal,
                    true,
                    None,
                );
            }
        }
    }
}

/// The turn body. Split out of `start_turn` so Task 8 can also call it with a
/// guard it acquired itself (`/reply` needs the guard's conflict detail before
/// it decides whether to open an SSE response at all).
///
/// # Stated non-goals — both are load-bearing, and both are one-line mistakes
///
/// 1. **This function performs NO whole-history rewrite.** It never calls
///    `SessionManager::replace_conversation` (the NAMED EXCEPTION) and never
///    calls `replace_conversation_preserving_tail` either. The only rewrite that
///    happens during a turn is the agent's own guarded compaction, inside
///    `Agent::reply`, which pairs its revision and its view through
///    `RewriteBasis` — a private struct with private fields and no field-wise
///    constructor, precisely so a conversation cannot be carried across an async
///    boundary, detached from its revision, and then used as an authoritative
///    rewrite. `extras.conversation_so_far` is a *seed* and must stay one;
///    making it a write here is that forbidden split, one layer up.
/// 2. **Events are published to the bus in stream order, never reordered,
///    filtered or coalesced.** #59's ordering invariant — *no
///    `MessagesPersisted` may precede a `Message` frame carrying one of the ids
///    it publishes* (`agent.rs`;
///    `docs/agent-loop/conversation-writeback-freshness.md`) — is a
///    producer-side property that the agent already satisfies, and since #66
///    satisfies BY CONSTRUCTION (the `persisted_ordering` seam: the frame cannot
///    be built except through one of three named shapes, and the yield-then-name
///    shape produces the ordering itself). Re-ordering here would make it false **at the
///    bus**, where no consumer-side flush can repair it, and the failure is
///    silent: a client that reads an id and then loses the stream claims every
///    stored row while holding none of the bodies, and the `expectedMessageIds`
///    guard truncates rows the user can still see. Coalescing is a per-client
///    concern and lives in `/reply`'s subscription (Task 8), not here.
pub async fn run_turn(
    state: Arc<AppState>,
    request: TurnRequest,
    turn_guard: crate::state::TurnGuard,
    cancel_token: CancellationToken,
) {
    run_turn_for_session(state, request, turn_guard, cancel_token, None).await;
}

pub(crate) async fn run_turn_for_session(
    state: Arc<AppState>,
    request: TurnRequest,
    turn_guard: crate::state::TurnGuard,
    cancel_token: CancellationToken,
    expected_incarnation: Option<i64>,
) {
    let session_id = request.session_id.clone();
    if turn_guard.session_id() != session_id {
        tracing::error!(
            request_session_id = %session_id,
            guard_session_id = %turn_guard.session_id(),
            "turn: refusing to run with another session's guard"
        );
        biorouter::agents::subagent_handle::record_child_turn_terminal(
            &session_id,
            biorouter::agents::SubagentResult::from_error(
                "Child turn was refused because its runtime guard belonged to another session",
            ),
        );
        return;
    }

    let turn_id = turn_guard.turn_id().to_string();
    let outcome = Arc::new(AtomicU8::new(TURN_OUTCOME_NONE));
    let stop_record = turn_guard.stop_record();
    let frame_log = turn_guard.stream();
    // Built off this frame and boxed ([`biorouter::agents::boxed_off_frame`]):
    // `run_turn`'s future, and every frame that moves it (`carry`, `scope`,
    // the task-local wrapper, `supervise_turn`), then holds a box rather than
    // the whole turn, and they all sit under the reply loop's frame.
    let outcome_for_body = Arc::clone(&outcome);
    let turn = biorouter::agents::boxed_off_frame(move || async move {
        if let Err(refusal) = crate::routes::session_reach::confirm_session_incarnation(
            state.session_manager(),
            &request.session_id,
            expected_incarnation,
        )
        .await
        {
            publish_turn_error(
                &request.session_id,
                refusal.message.to_owned(),
                "session_changed",
                TurnErrorScope::Session,
                false,
                None,
            );
            return;
        }
        run_turn_body(
            state,
            request,
            turn_id,
            cancel_token,
            outcome_for_body,
            (stop_record, frame_log),
            expected_incarnation,
        )
        .await
    });
    supervise_turn(session_id, turn_guard, outcome, turn).await;
}

/// Belt-and-braces sweep of a session's broadcast ring, which
/// `broadcast::channel` allocates in full (1024 slots) at creation. Held by
/// [`run_turn_body`] for the whole turn, so the sweep runs on every exit path
/// including an unwind.
///
/// Read the comment this replaces carefully if you are tempted to lean on this
/// guard: it claimed the registry was an insert-and-never-remove map and that
/// this sweep was what stopped the leak. That has not been true since `publish`
/// became a pure lookup that never inserts and `Subscription::drop` took
/// ownership of the reclaim — every ring in the registry now belongs to some
/// observer, and the last observer to leave frees it.
/// `session_events::release_if_idle` is still public *for* this call and says
/// so, so the sweep stays; but it is a second line of defence, not the
/// mechanism, and a reader who believes otherwise will draw the wrong
/// conclusion about who owns a ring.
struct BusRelease(String);

impl Drop for BusRelease {
    fn drop(&mut self) {
        let session_id = std::mem::take(&mut self.0);
        // Only when a runtime is still around: the guard can also unwind
        // during runtime teardown, where there is nothing to spawn onto.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            biorouter::session_events::release_if_idle(&session_id);
            return;
        };
        handle.spawn(async move {
            // Grace period, deliberately: at the instant `run_turn` returns,
            // the `/reply` SSE consumer is still holding its `Receiver` to
            // read the terminal frame, so an immediate call would always
            // find `receiver_count() > 0` and free nothing — and the entry
            // would then live forever for a session that never runs another
            // turn. 30 s also keeps a rapid back-and-forth from churning
            // one allocation per turn.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            biorouter::session_events::release_if_idle(&session_id);
        });
    }
}

/// BR-71 §4.5: a human typing into a subagent's tab is an intervention the
/// parent must hear about. Sessions of other types are untouched.
///
/// **An existing stamp is never overwritten**, and that is load-bearing rather
/// than defensive. `run_turn` is the ONE turn runner (Task 6), so a
/// `workspace_send_prompt mode:"turn"` injection arrives here too — already
/// carrying `ProvenanceKind::AgentInjection`, applied by
/// `workspace_extension.rs` before it calls `start_detached_turn`. Stamping it
/// `UserDirect` because the *target* happens to be a subagent would relabel
/// another agent's injection as a human steer, and
/// `conversation_has_user_direct` would then report `human_intervened: true` to
/// the parent for a run no human ever touched — the exact false positive that
/// helper's `agent_injected` case exists to rule out, reintroduced one layer up.
/// A message that already names its origin is not a human at a composer.
pub(crate) fn stamp_user_direct_if_subagent(
    message: biorouter::conversation::message::Message,
    session_type: biorouter::session::session_manager::SessionType,
) -> biorouter::conversation::message::Message {
    use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};
    if message.metadata.provenance.is_none()
        && session_type == biorouter::session::session_manager::SessionType::SubAgent
    {
        message.with_provenance(MessageProvenance {
            kind: ProvenanceKind::UserDirect,
            from_session_id: None,
            from_session_name: None,
        })
    } else {
        message
    }
}

/// Admit this turn when the chat is a subagent's
/// ([`biorouter::agents::subagent_handle::admit_child_turn`]), and then stamp
/// the message as the person's own input ([`stamp_user_direct_if_subagent`]).
/// Any other chat's message comes back unchanged.
fn admit_child_turn_message(session_id: &str, user_message: Message) -> Message {
    if biorouter::agents::subagent_handle::admit_child_turn(session_id) {
        stamp_user_direct_if_subagent(user_message, biorouter::session::SessionType::SubAgent)
    } else {
        user_message
    }
}

/// Everything [`run_turn_body`] resolves out of the store before it can ask the
/// provider for a single token. Produced by [`prepare_turn`].
struct TurnSetup {
    agent: Arc<biorouter::agents::Agent>,
    /// D20: the agent pinned out of the LRU for as long as the turn runs.
    _pin: TurnPin,
    session_config: SessionConfig,
    /// The turn's accumulator, already seeded and already carrying
    /// `user_message` as its last entry.
    all_messages: Conversation,
    /// The message to hand `agent.reply(...)`, **after** [`prepare_turn`] has
    /// stamped it. It must be this one and not the caller's original: the
    /// accumulator above already holds a clone of the stamped message, and two
    /// objects for one logical row that differ only in `metadata.provenance` is
    /// exactly the bug BR-71 §4.5 exists to prevent.
    user_message: Message,
    /// Index of the first message attributable to this generation. Provenance
    /// from an older child turn must not mark a later autonomous turn as human-
    /// intervened.
    turn_message_start: usize,
}

/// Drop a child whose delegated runtime profile could not be restored.
///
/// `restore_subagent_runtime_profile` installs the profile's grants one at a
/// time, so a failure part-way leaves a half-built agent cached under the
/// session id — reachable, and already holding whichever extensions landed
/// before the error. The next turn would take that agent as-is and never run
/// the check again. `POST /agent/resume` evicts on both of its refusal paths
/// for the same reason.
async fn evict_partially_restored_child(state: &Arc<AppState>, session_id: &str) {
    let _ = state.agent_manager.remove_session(session_id).await;
}

/// Put a delegated child back in the exact shape the daemon authored for it,
/// and refuse the turn if that is not possible.
///
/// A current child carries a profile for its prompt, structured response,
/// subworkflows, and exact grant set. A live agent recognizes the profile as
/// already installed and is left untouched; a cold one reconstructs it without
/// parsing the human-readable transcript.
///
/// A child with no profile has no daemon-authored grant set, and its legacy
/// `EnabledExtensionsState` snapshot is not a stand-in for one: that snapshot
/// can name `workspace` with an empty `available_tools`, which means EVERY
/// tool, and `load_extensions_from_session` would install it as an Explicit
/// entry OVER the four-tool injection delegation actually granted. The child
/// could then `workspace_open { new: { prompt } }` itself a fresh User session
/// carrying the machine's whole default extension set — an escape from the
/// delegated grant, out of a row the parent never authored. `POST /agent/resume`
/// already refuses the same row for the same reason.
///
/// An ordinary chat has no profile either, so the gate is scoped to `SubAgent`
/// rows. `false` means this turn's single terminal `TurnError` has been
/// published and the caller must return.
async fn restore_delegated_runtime_profile(
    state: &Arc<AppState>,
    session_id: &str,
    agent: &Arc<biorouter::agents::Agent>,
    session: &biorouter::session::Session,
) -> bool {
    let restored = match agent.restore_subagent_runtime_profile(session).await {
        Ok(restored) => restored,
        Err(e) => {
            tracing::error!(
                session_id,
                "turn: failed to restore subagent runtime profile: {}",
                biorouter::logging::error_kind(&e)
            );
            evict_partially_restored_child(state, session_id).await;
            publish_turn_error(
                session_id,
                format!("Failed to restore subagent runtime profile: {e}"),
                "subagent_runtime_restore_failed",
                TurnErrorScope::Session,
                false,
                None,
            );
            return false;
        }
    };

    if restored || session.session_type != biorouter::session::SessionType::SubAgent {
        return true;
    }

    tracing::error!(
        session_id,
        "turn: subagent has no delegated runtime profile"
    );
    evict_partially_restored_child(state, session_id).await;
    publish_turn_error(
        session_id,
        "Biorouter could not restore the delegated runtime profile for this subagent, so it \
         cannot take a turn. Ask the parent conversation to delegate the work again."
            .to_string(),
        "subagent_runtime_profile_missing",
        TurnErrorScope::Session,
        false,
        None,
    );
    false
}

/// The setup phase: resolve the session's agent, read the session, build its
/// `SessionConfig`, and seed the accumulator.
///
/// `None` means the turn is over and **this function has already published its
/// single terminal `TurnError`** — the caller returns without publishing
/// anything else. Split out of [`run_turn_body`] to keep that function under the
/// repo's 100-line ceiling; it is a phase boundary the code already had, not a
/// line-count slice, and every publish/return pair moved across it verbatim.
/// `user_message` is taken **by value** so the stamp below can shadow it and
/// both consumers — the accumulator and `agent.reply(...)` — see the same
/// object; the returned [`TurnSetup`] carries it back out.
async fn prepare_turn(
    state: &Arc<AppState>,
    session_id: &str,
    user_message: Message,
    reasoning_effort: Option<biorouter::agents::ReasoningEffort>,
    conversation_so_far: Option<Conversation>,
    expected_incarnation: Option<i64>,
) -> Option<TurnSetup> {
    // ⚠ WAIT for this session's extensions before running a turn on it.
    //
    // `/agent/start` kicks extension loading off in the background and returns
    // 200 immediately, so for roughly 300 ms a session answers with a couple of
    // tools before settling to its full set (measured 4/4; under concurrent
    // starts one session became "ready" holding 10 of 116). A turn inside that
    // window silently runs on a degraded toolset with no `subagent`, and the
    // model says "I cannot delegate" — **indistinguishable from the legitimate
    // condition-5 refusal**, which is what makes it expensive to diagnose.
    //
    // `/agent/resume` already awaited the same handle. This is the other half:
    // every interactive turn funnels through here.
    //
    // ⚠ It must NOT go inside `AppState::get_agent`, tempting as that is — the
    // background loader *itself* calls `get_agent` (`routes/agent.rs`), so a
    // wait there would have the loader waiting on itself. The wait belongs at
    // the points that consume a ready agent, not at the one that builds it.
    //
    // Best-effort by design: a load that failed is reported by the route that
    // started it, and a degraded turn still beats refusing to run. What this
    // buys is only that we do not start BEFORE the load settles. A second
    // caller blocks on the holder's mutex rather than skipping, so concurrent
    // waiters both wait.
    //
    // ⚠ D12a/D20: the agent is resolved, pinned and its steer queue OPENED
    // before that wait, not after it. The wait is up to 30 s and it runs with
    // the turn lock held: a composer showing a running turn refused every steer
    // for all of it (`/interrupt` also sat in the same wait before answering
    // 409). Resolving the agent first is safe — the background loader loads into
    // this same `Arc` — and `/interrupt` finds the pinned agent without waiting.
    let agent = match state.get_agent(session_id.to_string()).await {
        Ok(agent) => agent,
        Err(e) => {
            tracing::error!(
                "turn: failed to get session agent: {}",
                biorouter::logging::error_kind(&e)
            );
            publish_turn_error(
                session_id,
                format!("Failed to get session agent: {e}"),
                "agent_unavailable",
                TurnErrorScope::Session,
                true,
                None,
            );
            return None;
        }
    };
    let pin = TurnPin::register(state, session_id, &agent).await;
    // Continuable: this runner is the one that resumes a turn for a steer typed
    // after a safety stop (`drive_turn_with_continuations`).
    agent.prepare_continuable_soft_interrupt_turn();
    agent.loop_phase_prologue();

    let _ = state.take_extension_loading_task(session_id).await;
    state.remove_extension_loading_task(session_id).await;

    let manager = state.session_manager();
    let read = if let Some(incarnation) = expected_incarnation {
        manager
            .session_for_history(session_id, incarnation, true, |_| true)
            .await
            .and_then(|row| row.ok_or_else(|| anyhow::anyhow!("The chat is no longer available")))
    } else {
        manager.get_session(session_id, true).await
    };
    let session = match read {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("turn: failed to read session: {e}");
            abandon_prepared_turn(session_id, &agent).await;
            publish_turn_error(
                session_id,
                format!("Failed to read session: {e}"),
                "session_unavailable",
                TurnErrorScope::Session,
                true,
                None,
            );
            return None;
        }
    };

    if let Err(e) = agent.restore_persisted_provider_if_missing(&session).await {
        tracing::error!(
            session_id,
            "turn: failed to restore persisted provider: {}",
            biorouter::logging::error_kind(&e)
        );
        abandon_prepared_turn(session_id, &agent).await;
        publish_turn_error(
            session_id,
            format!("Failed to restore session provider: {e}"),
            "provider_restore_failed",
            TurnErrorScope::Provider,
            false,
            None,
        );
        return None;
    }

    if !restore_delegated_runtime_profile(state, session_id, &agent, &session).await {
        abandon_prepared_turn(session_id, &agent).await;
        return None;
    }

    if session.session_type != biorouter::session::SessionType::SubAgent {
        let _ =
            biorouter::agents::boxed_off_frame(|| state.load_session_extensions(&session, &agent))
                .await;
    }

    // BR-71 §4.5: a human typing into a subagent's tab (its composer posts to
    // /reply like any other tab) is an intervention the parent must hear about.
    // It has to happen HERE, above the accumulator seed below, so the row the
    // telemetry accumulator keeps and the message the agent replies to are the
    // same stamped object.
    let user_message = stamp_user_direct_if_subagent(user_message, session.session_type);

    let session_config = SessionConfig {
        id: session_id.to_string(),
        schedule_id: session.schedule_id.clone(),
        max_turns: None,
        max_tool_calls: None,
        budget: None,
        retry_config: None,
        // `ReasoningEffort` is `Copy`, so this is a plain move-out-of-a-copy;
        // the field types on both sides are `Option<ReasoningEffort>`.
        reasoning_effort,
    };

    // Seed the accumulator. NO STORAGE WRITE HAPPENS HERE — see [`run_turn`]'s
    // stated non-goal 1, and `TurnExtras.conversation_so_far`'s doc.
    //
    // `Some(_)` is the conversation `/reply` already validated and stored via
    // `apply_client_writeback` before spawning this task; `None` is every other
    // caller, which starts from the session's own history. The trailing push is
    // load-bearing and must not be dropped: without it
    // `emit_completion_metrics`' fallback `message_count` is off by one and
    // `track_tool_telemetry`'s lookup base differs by a message.
    let mut all_messages =
        conversation_so_far.unwrap_or_else(|| session.conversation.clone().unwrap_or_default());
    let turn_message_start = all_messages.len();
    all_messages.push(user_message.clone());

    Some(TurnSetup {
        agent,
        _pin: pin,
        session_config,
        all_messages,
        user_message,
        turn_message_start,
    })
}

/// The setup failed after the steer queue was opened: store what the prologue
/// accepted, marked unanswered, so a 202 never becomes nothing (D12a).
async fn abandon_prepared_turn(session_id: &str, agent: &biorouter::agents::Agent) {
    let mut sink = Conversation::new_unvalidated(Vec::new());
    if let Err(error) = settle_accepted_interrupts(session_id, &mut sink, agent).await {
        tracing::error!("turn: failed to settle accepted interrupts: {error}");
    }
    agent.mark_loop_idle();
}

/// Best-effort LLM session rename — always spawned, unlike a tail on the lazy
/// reply stream which an early `break` in [`drive_stream`] would skip, leaving
/// the session stuck on "New chat".
fn spawn_session_rename(agent: &Arc<biorouter::agents::Agent>, session_id: &str) {
    let agent_for_rename = agent.clone();
    let session_id_for_rename = session_id.to_string();
    tokio::spawn(async move {
        agent_for_rename
            .maybe_rename_session(&session_id_for_rename)
            .await;
    });
}

/// The teardown phase: session-completion telemetry, the authoritative
/// end-of-turn token read, and — for a turn that did not already publish a
/// terminal error — the `TurnFinished` frame.
///
/// `cancel_token` rather than a precomputed flag, deliberately: the exit-type
/// label and the finish reason are two **separate** reads of the token, at the
/// two points the pre-split code read it (before and after the metrics await).
/// Collapsing them into one read would change what a turn cancelled inside
/// `emit_completion_metrics` reports.
struct TurnFinish<'a> {
    session_id: &'a str,
    session_type: &'static str,
    terminal_error: bool,
    cancel_token: &'a CancellationToken,
    turn_started: std::time::Instant,
    fallback_message_count: usize,
    outcome: &'a AtomicU8,
    /// D17: the orphan reaper ended this turn.
    reaped: bool,
}

async fn finish_turn(state: &Arc<AppState>, finish: TurnFinish<'_>) {
    let TurnFinish {
        session_id,
        session_type,
        terminal_error,
        cancel_token,
        turn_started,
        fallback_message_count,
        outcome,
        reaped,
    } = finish;
    let exit_type = if terminal_error {
        "error"
    } else if cancel_token.is_cancelled() {
        "cancelled"
    } else {
        "normal"
    };
    emit_completion_metrics(
        state,
        session_id,
        session_type,
        exit_type,
        turn_started.elapsed(),
        fallback_message_count,
    )
    .await;

    // BR-52: one authoritative read at the end of the turn — the single point
    // where a client's token readout is reconciled with the store, so nothing
    // written outside this turn (a background eager compaction, a concurrent
    // scheduled run) can leave the UI on a stale count.
    let final_token_state = get_token_state(state.session_manager(), session_id).await;

    if !terminal_error {
        session_events::publish(
            session_id,
            SessionBusEvent::TurnFinished {
                // D17: a reap is not a Stop, and no surface may draw it as one.
                reason: if cancel_token.is_cancelled() && reaped {
                    "orphaned".into()
                } else if cancel_token.is_cancelled() {
                    "cancelled".into()
                } else {
                    "stop".into()
                },
                token_state: Some(final_token_state),
            },
        );
        outcome.store(TURN_TERMINAL_PUBLISHED, Ordering::Release);
    }
}

fn register_detached_turn_work(
    enabled: bool,
    session_id: &str,
    cancel_token: &CancellationToken,
) -> Option<biorouter_mcp::active_work::ActiveWorkGuard> {
    use biorouter_mcp::active_work::{ActiveWorkGuard, ActiveWorkKind};
    enabled.then(|| {
        let token = cancel_token.clone();
        let cancel: std::sync::Arc<dyn Fn() + Send + Sync> =
            std::sync::Arc::new(move || token.cancel());
        ActiveWorkGuard::register(
            ActiveWorkKind::DetachedTurn,
            "detached workspace turn",
            Some(format!("session {session_id}")),
            Some(session_id.to_string()),
            Some(cancel),
        )
    })
}

async fn history_turn_still_current(
    state: &AppState,
    session_id: &str,
    expected_incarnation: Option<i64>,
) -> bool {
    crate::routes::session_reach::confirm_session_incarnation(
        state.session_manager(),
        session_id,
        expected_incarnation,
    )
    .await
    .is_ok()
}

async fn prepare_current_turn(
    state: &Arc<AppState>,
    session_id: &str,
    user_message: Message,
    (reasoning_effort, conversation_so_far): (
        Option<biorouter::agents::ReasoningEffort>,
        Option<Conversation>,
    ),
    expected_incarnation: Option<i64>,
    (cancel_token, setup_failure_messages, outcome): (&CancellationToken, &Conversation, &AtomicU8),
) -> Option<TurnSetup> {
    let Some(TurnSetup {
        agent,
        _pin,
        session_config,
        all_messages,
        user_message,
        turn_message_start,
    }) = biorouter::agents::boxed_off_frame(|| {
        prepare_turn(
            state,
            session_id,
            user_message,
            reasoning_effort,
            conversation_so_far,
            expected_incarnation,
        )
    })
    .await
    else {
        if history_turn_still_current(state, session_id, expected_incarnation).await {
            record_setup_failure(
                state,
                session_id,
                cancel_token,
                setup_failure_messages,
                outcome,
            )
            .await;
        }
        return None;
    };

    if !history_turn_still_current(state, session_id, expected_incarnation).await {
        abandon_prepared_turn(session_id, &agent).await;
        publish_turn_error(
            session_id,
            crate::routes::session_reach::session_changed()
                .message
                .to_owned(),
            "session_changed",
            TurnErrorScope::Session,
            false,
            None,
        );
        return None;
    }
    Some(TurnSetup {
        agent,
        _pin,
        session_config,
        all_messages,
        user_message,
        turn_message_start,
    })
}

async fn run_turn_body(
    state: Arc<AppState>,
    request: TurnRequest,
    turn_id: String,
    cancel_token: CancellationToken,
    outcome: Arc<AtomicU8>,
    (stop_record, frame_log): (
        crate::state::TurnStopRecord,
        Arc<crate::turn_stream::TurnStream>,
    ),
    expected_incarnation: Option<i64>,
) {
    let TurnRequest {
        session_id,
        mut user_message,
        extras,
    } = request;
    let turn_started = std::time::Instant::now();

    // Defer scheduled background jobs while a turn is in flight.
    let _interactive_turn = biorouter::scheduler::interactive_turn_guard();

    let _bus_release = BusRelease(session_id.clone());

    let _active_work =
        register_detached_turn_work(extras.register_active_work, &session_id, &cancel_token);

    user_message = admit_child_turn_message(&session_id, user_message);
    let setup_failure_messages =
        Conversation::new_unvalidated(std::iter::once(user_message.clone()));

    biorouter::agents::subagent_handle::open_parent_continuation_admission(&session_id);
    session_events::publish(&session_id, SessionBusEvent::TurnStarted { turn_id });

    // One terminal event per turn, always. Every exit path below publishes
    // exactly one `TurnError` or one `TurnFinished`, never both and never two —
    // and the one exit path that cannot publish anything, a panic, is covered
    // by `supervise_turn`, which publishes `internal_error` while this session's
    // turn guard is still held. The two phases split out of this function,
    // [`prepare_turn`] and [`finish_turn`], each own their share of that
    // guarantee and nothing else publishes a terminal on this path.
    //
    // Every terminal goes through [`publish_turn_error`], whose `provider_kind`
    // is a parameter rather than a hardcoded `None`: it is one of the three
    // fields the desktop's rate-limit/retry/compaction recovery reads, and
    // `classify_abort` is the only thing in the process that produces it.
    let Some(TurnSetup {
        agent,
        _pin,
        session_config,
        mut all_messages,
        user_message,
        turn_message_start,
    }) = prepare_current_turn(
        &state,
        &session_id,
        user_message,
        (extras.reasoning_effort, extras.conversation_so_far),
        expected_incarnation,
        (&cancel_token, &setup_failure_messages, &outcome),
    )
    .await
    else {
        return;
    };

    // Item A: the decision markers this chat already holds, taken before the
    // turn runs, so a child's result names this turn's marker and never an
    // older one a compaction moved past `turn_message_start`.
    let earlier_decision_turns =
        biorouter::agents::subagent_handler::decision_marker_turns(all_messages.messages());

    // D12a: the steer queue is already open (`prepare_turn`), so the reply's own
    // prologue — hooks, the auto-compaction model call, context — accepts steers
    // too. D20: `_pin` keeps this agent out of the LRU until the turn ends; an
    // agent evicted mid-turn would make `/interrupt` resolve a FRESH one whose
    // queue no loop drains.
    let Some(stream) = open_reply_stream(
        &state,
        &session_id,
        &agent,
        (user_message, &session_config, extras.public_only),
        &cancel_token,
        (&all_messages, turn_message_start),
        &outcome,
    )
    .await
    else {
        return;
    };

    let mut stopped_rows = Vec::new();
    let terminal_error = biorouter::agents::boxed_off_frame(|| {
        drive_turn_with_continuations(
            &session_id,
            stream,
            &agent,
            &session_config,
            (&cancel_token, &stop_record),
            &mut all_messages,
            &mut stopped_rows,
        )
    })
    .await;
    agent.mark_loop_idle();
    // Before `finish_turn`, and so before the guard retires: a cancel waiting on
    // that retirement reads this record the moment it wakes.
    stop_record.record(stopped_rows);

    // Item A: a later generation of a subagent (the person typed into its tab,
    // or the chat that started it sent it a prompt) reports a monitor's stop
    // the way the delegated run does. The registry keeps the turn's first stop
    // after the stream ends; taken once, here. For a chat that is no one's
    // subagent nothing reads it, and `record_child_turn_terminal` matches no
    // handle. Item B the same way: why the chat that started it stopped it.
    record_child_turn_end(
        &state,
        &session_id,
        &agent,
        (terminal_error, cancel_token.is_cancelled()),
        (&all_messages, turn_message_start),
        &outcome,
        earlier_decision_turns,
    )
    .await;

    spawn_session_rename(&agent, &session_id);

    finish_turn(
        &state,
        TurnFinish {
            session_id: &session_id,
            session_type: extras.kind.session_type(),
            terminal_error,
            cancel_token: &cancel_token,
            turn_started,
            fallback_message_count: all_messages.len(),
            outcome: &outcome,
            reaped: frame_log.was_reaped(),
        },
    )
    .await;
}

/// Drive a turn's reply stream to its end — and, when the loop stopped at a
/// safety limit and the person typed a steer after it, keep going with that
/// steer under the SAME turn: the same `TurnGuard`, the same turn id, the same
/// bus bracket, so the composer's spinner stays honest and exactly one
/// `TurnFinished` is published (the open question in fix/steer-always-lands,
/// decided: accept the steer). Bounded: every continuation needs a new human
/// steer. Returns `true` when a terminal error was published.
///
/// Afterwards it settles the steer queue once more. Idempotent, and needed: a
/// reply that returned early without entering the loop (a slash command, a
/// privacy refusal, a failed compaction) leaves a queue this runner opened.
async fn drive_turn_with_continuations<'a>(
    session_id: &str,
    first: futures::stream::BoxStream<'a, anyhow::Result<AgentEvent>>,
    agent: &'a Arc<biorouter::agents::Agent>,
    session_config: &biorouter::agents::SessionConfig,
    (cancel_token, cancel_record): (&CancellationToken, &crate::state::TurnStopRecord),
    all_messages: &mut Conversation,
    stopped_rows: &mut Vec<Message>,
) -> bool {
    let mut stream = first;
    loop {
        let terminal_error = drive_stream(
            session_id,
            stream,
            (cancel_token, cancel_record),
            all_messages,
            Some(agent.as_ref()),
            stopped_rows,
        )
        .await;
        if terminal_error || cancel_token.is_cancelled() {
            return terminal_error;
        }
        let Some(steer) = agent.take_continuation_steer(session_id) else {
            break;
        };
        // The steer is the person's next message: every surface draws it now,
        // under the id the store will hold it by.
        all_messages.push(steer.clone());
        session_events::publish(
            session_id,
            SessionBusEvent::Agent(AgentEvent::Message(steer.clone())),
        );
        stream = match agent
            .continue_turn_for_steer(steer, session_config.clone(), Some(cancel_token.clone()))
            .await
        {
            Ok(next) => next,
            Err(error) => {
                if let Err(settle) =
                    settle_accepted_interrupts(session_id, all_messages, agent).await
                {
                    tracing::error!("turn: failed to settle accepted interrupts: {settle}");
                }
                tracing::error!(
                    "turn: failed to continue the turn for a steer: {}",
                    biorouter::logging::error_kind(&error)
                );
                publish_turn_error(
                    session_id,
                    error.to_string(),
                    "inference_start_failed",
                    TurnErrorScope::Inference,
                    false,
                    None,
                );
                return true;
            }
        };
    }
    if let Err(error) = settle_accepted_interrupts(session_id, all_messages, agent).await {
        tracing::error!("turn: failed to settle accepted interrupts: {error}");
        publish_turn_error(
            session_id,
            error.to_string(),
            "interrupt_settlement_failed",
            TurnErrorScope::Session,
            false,
            None,
        );
        return true;
    }
    false
}

/// D20: the turn's agent, pinned out of the `AgentManager` LRU until the turn
/// ends however it ends. Released on drop, on the runtime if there is one — the
/// shape `subagent_handler::Deregister` and `apps::ConsultRegistration` use.
struct TurnPin {
    manager: Arc<biorouter::execution::manager::AgentManager>,
    agent: Arc<biorouter::agents::Agent>,
    session_id: String,
}

impl TurnPin {
    async fn register(
        state: &Arc<AppState>,
        session_id: &str,
        agent: &Arc<biorouter::agents::Agent>,
    ) -> Self {
        let manager = state.agent_manager.clone();
        manager
            .register_agent(session_id.to_string(), Arc::clone(agent))
            .await;
        Self {
            manager,
            agent: Arc::clone(agent),
            session_id: session_id.to_string(),
        }
    }
}

impl Drop for TurnPin {
    fn drop(&mut self) {
        let manager = self.manager.clone();
        let agent = self.agent.clone();
        let session_id = std::mem::take(&mut self.session_id);
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    manager.deregister_agent_if_same(&session_id, &agent).await;
                });
            }
            Err(_) => tracing::debug!(
                "no tokio runtime while unpinning the turn agent for {session_id}; \
                 the pin is left to the process exit"
            ),
        }
    }
}

/// Open the turn's reply stream. When it cannot open, a steer accepted during
/// the prologue is stored, marked unanswered, before the failure is reported
/// ([`report_reply_start_failure`]), and `None` comes back: the turn is over.
/// Split out of [`run_turn_body`] only to keep it under clippy's line budget.
async fn open_reply_stream<'a>(
    state: &AppState,
    session_id: &str,
    agent: &'a biorouter::agents::Agent,
    (user_message, session_config, public_only): (Message, &SessionConfig, bool),
    cancel_token: &CancellationToken,
    turn_messages: (&Conversation, usize),
    outcome: &AtomicU8,
) -> Option<futures::stream::BoxStream<'a, anyhow::Result<AgentEvent>>> {
    // Each future is built off this frame ([`biorouter::agents::boxed_off_frame`]),
    // which is live under the whole reply prologue.
    let reply = biorouter::agents::boxed_off_frame(|| {
        agent.reply(
            user_message,
            session_config.clone(),
            Some(cancel_token.clone()),
        )
    });
    // The limit covers the reply's own prologue, where the model is sampled, and
    // ends with it: a person's later message in the same turn is not under it.
    let opened = if public_only {
        biorouter::privacy::next_turn::public_only(reply).await
    } else {
        reply.await
    };
    match opened {
        Ok(stream) => Some(stream),
        Err(e) => {
            biorouter::agents::boxed_off_frame(|| abandon_prepared_turn(session_id, agent)).await;
            biorouter::agents::boxed_off_frame(|| {
                report_reply_start_failure(
                    state,
                    session_id,
                    &e,
                    cancel_token,
                    turn_messages,
                    outcome,
                )
            })
            .await;
            None
        }
    }
}

/// A turn whose reply stream ran has ended: record the child's outcome with the
/// turn's first monitor stop, the decision markers the chat held before the
/// turn (`earlier_turns`), and why the chat that started a subagent stopped it
/// ([`note_child_turn_stop_cause`]). `cancelled` is the turn's one sample of
/// its token. Split out of [`run_turn_body`] only to keep it under clippy's
/// line budget.
async fn record_child_turn_end(
    state: &AppState,
    session_id: &str,
    agent: &biorouter::agents::Agent,
    (terminal_error, cancelled): (bool, bool),
    turn_messages: (&Conversation, usize),
    outcome: &AtomicU8,
    earlier_turns: std::collections::HashSet<String>,
) {
    record_child_turn_outcome_with(
        session_id,
        terminal_error,
        cancelled,
        turn_messages,
        outcome,
        ChildTurnDecisions {
            monitor_stop: agent.take_monitor_stop(session_id),
            earlier_turns,
            stop_cause: biorouter::agents::boxed_off_frame(|| {
                note_child_turn_stop_cause(state, session_id, cancelled)
            })
            .await,
            stop: agent.last_turn_stop(),
        },
    );
}

/// The reply stream never opened: publish the turn's one terminal and record the
/// child outcome, exactly as the inline arm in [`run_turn_body`] used to, with
/// why the chat that started a subagent stopped it ([`note_child_turn_stop_cause`]).
/// Split out only to keep that function under clippy's line budget.
async fn report_reply_start_failure(
    state: &AppState,
    session_id: &str,
    error: &anyhow::Error,
    cancel_token: &CancellationToken,
    turn_messages: (&Conversation, usize),
    outcome: &AtomicU8,
) {
    tracing::error!(
        "turn: failed to start reply stream: {}",
        biorouter::logging::error_kind(error)
    );
    // Before the terminal, so the child's chat says why the turn stopped first.
    let cancelled = cancel_token.is_cancelled();
    let stop_cause = note_child_turn_stop_cause(state, session_id, cancelled).await;
    publish_turn_error(
        session_id,
        error.to_string(),
        "inference_start_failed",
        TurnErrorScope::Inference,
        false,
        None,
    );
    record_child_turn_outcome_with(
        session_id,
        true,
        cancelled,
        turn_messages,
        outcome,
        ChildTurnDecisions {
            stop_cause,
            ..ChildTurnDecisions::default()
        },
    );
}

/// [`prepare_turn`] failed, and has already published the turn's terminal.
async fn record_setup_failure(
    state: &AppState,
    session_id: &str,
    cancel_token: &CancellationToken,
    setup_messages: &Conversation,
    outcome: &AtomicU8,
) {
    let cancelled = cancel_token.is_cancelled();
    let stop_cause = biorouter::agents::boxed_off_frame(|| {
        note_child_turn_stop_cause(state, session_id, cancelled)
    })
    .await;
    record_child_turn_outcome_with(
        session_id,
        true,
        cancelled,
        (setup_messages, 0),
        outcome,
        ChildTurnDecisions {
            stop_cause,
            ..ChildTurnDecisions::default()
        },
    );
}

/// Item B, for a later turn of a subagent (one the daemon runs after its
/// delegated run finished): when the chat that started the subagent stopped
/// this turn ([`biorouter::agents::subagent_handle::stop_delegated_children`]),
/// store why in the subagent's own chat and hand the reason back for the
/// turn's result.
///
/// The stop records its reason on the subagent's handle and cancels the turn
/// through the daemon, which leaves the handle's token alone, so the delegated
/// run's completion, the only other reader, never sees it. `cancelled` is the
/// turn's one sample of its token, the same one its result is classified
/// with: a turn that was not cancelled was not stopped. The notice is
/// user-only, as the delegated run's is, so a later turn does not read it as
/// context, and it is published only once it is stored. A failure to store it
/// is logged; the result still says why.
async fn note_child_turn_stop_cause(
    state: &AppState,
    session_id: &str,
    cancelled: bool,
) -> Option<biorouter::agents::subagent_handle::ChildStopCause> {
    if !cancelled {
        return None;
    }
    let cause = biorouter::agents::subagent_handle::child_turn_stop_cause(session_id)?;
    let mut notice = Message::assistant()
        .with_system_notification(
            biorouter::conversation::message::SystemNotificationType::InlineMessage,
            cause.sentence(),
        )
        .user_only();
    match state
        .session_manager()
        .add_message_adopting_uid(session_id, &mut notice)
        .await
    {
        Ok(()) => session_events::publish(
            session_id,
            SessionBusEvent::Agent(AgentEvent::Message(notice)),
        ),
        Err(e) => tracing::warn!(
            session_id,
            error = %e,
            "could not store why a stopped subagent turn was stopped; its result still says so"
        ),
    }
    Some(cause)
}

#[cfg(test)]
fn record_child_turn_outcome(
    session_id: &str,
    terminal_error: bool,
    cancelled: bool,
    all_messages: &Conversation,
    turn_message_start: usize,
    outcome: &AtomicU8,
) {
    record_child_turn_outcome_with(
        session_id,
        terminal_error,
        cancelled,
        (all_messages, turn_message_start),
        outcome,
        ChildTurnDecisions::default(),
    );
}

/// What the turn's decision models did, for a subagent's result: a monitor's
/// stop of the turn ([`biorouter::agents::Agent::take_monitor_stop`]) and the
/// decision markers that were already in the chat before the turn began. And
/// why the chat that started the subagent stopped the turn, when it did
/// ([`note_child_turn_stop_cause`]), and how the reply loop ended, so a turn a
/// limit stopped does not read as completed.
#[derive(Default)]
struct ChildTurnDecisions {
    monitor_stop: Option<biorouter::decision::settings::MonitorStopReport>,
    earlier_turns: std::collections::HashSet<String>,
    stop_cause: Option<biorouter::agents::subagent_handle::ChildStopCause>,
    stop: Option<biorouter::agents::turn_stop_record::TurnStopRecord>,
}

fn record_child_turn_outcome_with(
    session_id: &str,
    terminal_error: bool,
    cancelled: bool,
    (all_messages, turn_message_start): (&Conversation, usize),
    outcome: &AtomicU8,
    decisions: ChildTurnDecisions,
) {
    let turn_messages = Conversation::new_unvalidated(
        all_messages
            .messages()
            .iter()
            .skip(turn_message_start)
            .cloned(),
    );
    // Classified from the child's own rows: the decision marker and the
    // monitors' notices come after its closing text, and only the person sees
    // them (`without_user_only_notices`).
    let transcript = biorouter::agents::subagent_handler::without_user_only_notices(&turn_messages);
    let mut child_result = if terminal_error {
        biorouter::agents::SubagentResult::from_aborted_turn(
            &transcript,
            "child_turn_error",
            "Child turn ended with an error; inspect its conversation for the classified cause",
        )
    } else {
        biorouter::agents::SubagentResult::from_run(&transcript, None, true, decisions.stop)
    };
    if cancelled {
        child_result.mark_cancelled();
    }
    // After `mark_cancelled`, so a monitor's reason stays the summary's first
    // line.
    biorouter::agents::subagent_handler::apply_child_decisions(
        &mut child_result,
        decisions.monitor_stop.as_ref(),
        biorouter::agents::subagent_handler::decision_marker_text(
            turn_messages.messages(),
            &decisions.earlier_turns,
        ),
    );
    // Last, as the delegated run's completion does: the chat that started the
    // subagent stopping it is the summary's first line.
    if let Some(cause) = decisions.stop_cause.as_ref().filter(|_| cancelled) {
        child_result.note_stop_cause(cause);
    }
    child_result.human_intervened =
        biorouter::agents::subagent_result::conversation_has_user_direct(&turn_messages);
    biorouter::agents::subagent_handle::record_child_turn_terminal(session_id, child_result);
    outcome.store(
        if terminal_error {
            TURN_TERMINAL_PUBLISHED
        } else if cancelled {
            TURN_OUTCOME_CANCELLED
        } else {
            TURN_OUTCOME_STOP
        },
        Ordering::Release,
    );
}

/// Publish one `TurnError` frame for `session_id`.
///
/// A free function rather than a closure inside any one phase, because all four
/// of them — [`prepare_turn`], [`run_turn_body`], [`drive_stream`] and
/// [`supervise_turn`] — publish terminals, and they must all produce the same
/// envelope: `scope`, `retryable` and `provider_kind` are exactly the three
/// fields the desktop's rate-limit / retry / compaction recovery keys off, and
/// nothing else in the process emits them.
fn publish_turn_error(
    session_id: &str,
    message: String,
    code: &str,
    scope: TurnErrorScope,
    retryable: bool,
    provider_kind: Option<String>,
) {
    session_events::publish(
        session_id,
        SessionBusEvent::TurnError {
            message,
            code: code.to_string(),
            scope: scope.wire_value().to_string(),
            retryable,
            provider_kind,
        },
    );
}

/// Drain the agent's event stream onto the session bus, returning `true` when
/// the turn ended on a **published terminal error**.
///
/// Split out of [`run_turn`] because [`run_turn`] as a whole is not testable
/// without a provider: a provider-less agent fails inside `agent.reply` and
/// never reaches this loop, so the abort classifier's integration with the
/// stream, the "an abort is republished classified and NOT also raw" rule and
/// the cancellation escape would every one of them be uncovered. Generic over
/// the stream so a test can supply the exact events it wants — including a
/// stream that never yields at all.
///
/// Events are published in stream order, never reordered, filtered or
/// coalesced; see [`run_turn`]'s stated non-goal 2 for why that is load-bearing.
async fn settle_accepted_interrupts(
    session_id: &str,
    all_messages: &mut Conversation,
    agent: &biorouter::agents::Agent,
) -> anyhow::Result<Vec<Message>> {
    biorouter::agents::subagent_handle::begin_parent_closing(session_id);
    let settled = agent
        .settle_carried_over_soft_interrupts(session_id)
        .await?;
    for message in &settled {
        all_messages.push(message.clone());
        session_events::publish(
            session_id,
            SessionBusEvent::Agent(AgentEvent::Message(message.clone())),
        );
    }
    Ok(settled)
}

async fn drain_delegated_work_after_forced_exit(
    session_id: &str,
    all_messages: &mut Conversation,
    agent: &biorouter::agents::Agent,
    cancel_token: &CancellationToken,
) -> anyhow::Result<()> {
    while let Some(message) = agent
        .next_native_supervision_message_after_forced_exit(session_id, Some(cancel_token.clone()))
        .await?
    {
        all_messages.push(message.clone());
        session_events::publish(
            session_id,
            SessionBusEvent::Agent(AgentEvent::Message(message)),
        );
    }
    Ok(())
}

/// Settle a reply stream the runner is abandoning (a cancel, or a failed
/// stream) through the one helper that writes prose, then steers, then the
/// note `end` leaves (D19). Returns `true` when it had to publish a terminal
/// error of its own.
async fn settle_interrupted(
    session_id: &str,
    in_flight: &Conversation,
    all_messages: &mut Conversation,
    agent: &biorouter::agents::Agent,
    end: biorouter::agents::stopped_turn::TurnEnd,
    stop_record: &mut Vec<Message>,
) -> bool {
    biorouter::agents::subagent_handle::begin_parent_closing(session_id);
    match agent
        .settle_interrupted_turn_as(session_id, in_flight.messages(), end)
        .await
    {
        Ok(rows) => {
            // The prose is deliberately NOT published: every observer already
            // holds this reply chunk by chunk under the same id, and the SSE
            // coalescer would join a second, whole copy onto an unflushed tail.
            stop_record.extend(rows.prose);
            for message in rows.steers {
                all_messages.push(message.clone());
                session_events::publish(
                    session_id,
                    SessionBusEvent::Agent(AgentEvent::Message(message.clone())),
                );
                stop_record.push(message);
            }
            // Published so a second window following the chat shows it too, but
            // NOT pushed into `all_messages`: that is the turn's output, and a
            // delegated child's result is read from it.
            if let Some(notice) = rows.notice {
                session_events::publish(
                    session_id,
                    SessionBusEvent::Agent(AgentEvent::Message(notice.clone())),
                );
                stop_record.push(notice);
            }
            false
        }
        Err(error) => {
            tracing::error!("turn: failed to settle accepted interrupts: {error}");
            publish_turn_error(
                session_id,
                error.to_string(),
                "interrupt_settlement_failed",
                TurnErrorScope::Session,
                false,
                None,
            );
            true
        }
    }
}

async fn publish_stream_failure(
    session_id: &str,
    error: anyhow::Error,
    in_flight: &Conversation,
    all_messages: &mut Conversation,
    agent: Option<&biorouter::agents::Agent>,
    cancel_token: &CancellationToken,
) {
    if let Some(agent) = agent {
        if settle_interrupted(
            session_id,
            in_flight,
            all_messages,
            agent,
            biorouter::agents::stopped_turn::TurnEnd::Failed,
            &mut Vec::new(),
        )
        .await
        {
            return;
        }
        if let Err(supervision_error) =
            drain_delegated_work_after_forced_exit(session_id, all_messages, agent, cancel_token)
                .await
        {
            tracing::error!("turn: failed to supervise delegated work: {supervision_error}");
            publish_turn_error(
                session_id,
                supervision_error.to_string(),
                "delegated_supervision_failed",
                TurnErrorScope::Session,
                false,
                None,
            );
            return;
        }
    }
    tracing::error!(
        "turn: stream error: {}",
        biorouter::logging::error_kind(&error)
    );
    publish_turn_error(
        session_id,
        error.to_string(),
        "inference_error",
        TurnErrorScope::Inference,
        false,
        None,
    );
}

/// `stop_record` receives the rows a STOP of this turn wrote to the transcript,
/// in the order they were stored: the prose the reply had streamed, the steers
/// it had accepted, and the note the turn ends on (item 7; the cancel note when
/// `cancel_record` says the person cancelled it, the short "Stopped." line
/// otherwise). The runner hands them to
/// the cancel that is waiting on this turn, so the window that pressed Stop can
/// show what a reload will show without re-reading the whole chat. Left empty by
/// every ending that is not a Stop.
async fn drive_stream(
    session_id: &str,
    stream: futures::stream::BoxStream<'_, anyhow::Result<AgentEvent>>,
    (cancel_token, cancel_record): (&CancellationToken, &crate::state::TurnStopRecord),
    all_messages: &mut Conversation,
    agent: Option<&biorouter::agents::Agent>,
    stop_record: &mut Vec<Message>,
) -> bool {
    let mut stream = Some(stream);
    // Item 7: what this iteration has streamed and the store may not yet hold —
    // every `Message` since the last `MessagesPersisted` (the agent publishes the
    // ids an iteration took right after writing it). A Stop drops the stream
    // before its tail can write these, so the cancel arm below hands them to the
    // agent instead. Folded with `Conversation::push`, like `all_messages`: a
    // streamed reply arrives as many same-id chunks.
    let mut in_flight = Conversation::new_unvalidated(Vec::new());
    // The cancel arm wrote the note itself; the tail below must not write a
    // second one.
    let mut stop_settled = false;
    // Who cancelled decides the note: asked only once the token has tripped,
    // which the person's door does only after saying so.
    let cancelled = || {
        biorouter::agents::stopped_turn::TurnEnd::cancelled(cancel_record.cancelled_by_the_person())
    };
    loop {
        // The hard cancellation escape. Without it this loop can only end when
        // the agent yields, and `AppState::cancel_turn` deliberately does not
        // remove the session's map entry — it relies on the `TurnGuard`
        // clearing the slot as the turn task unwinds. So an agent parked inside
        // a provider call that never observes the token would hold the turn
        // lock indefinitely and every later `/reply` for that session would
        // 409 until the daemon restarted; it would also make
        // `ActiveWorkKind::DetachedTurn`'s cancel closure, which does nothing
        // but trip this token, a no-op.
        //
        // Unbiased, exactly like `/reply`'s `select!`: a stream item that is
        // already ready may still be processed in the iteration the token
        // trips. That is the behaviour Task 8 replaces, so it is the behaviour
        // reproduced here.
        let item = tokio::select! {
            _ = cancel_token.cancelled() => {
                tracing::info!("turn: cancelled");
                // Release any suspended SQLite transaction before settlement writes.
                drop(stream.take());
                if let Some(agent) = agent {
                    // The prose first, so the store reads in the order things
                    // happened: the reply was streaming when a steer arrived, and
                    // the steer was never answered. See `settle_interrupted`.
                    if settle_interrupted(session_id, &in_flight, all_messages, agent, cancelled(), stop_record).await {
                        return true;
                    }
                    stop_settled = true;
                }
                break;
            }
            item = stream.as_mut().expect("the stream is live until cancellation").next() => item,
        };
        let Some(item) = item else { break };

        match item {
            Ok(event) => {
                // Bookkeeping that belongs to the TURN, not to any consumer:
                // telemetry and the accumulated conversation used by the
                // completion metrics.
                match &event {
                    AgentEvent::Message(message) => {
                        for content in &message.content {
                            track_tool_telemetry(content, all_messages.messages());
                        }
                        all_messages.push(message.clone());
                        in_flight.push(message.clone());
                    }
                    AgentEvent::HistoryReplaced(new_messages) => {
                        *all_messages = new_messages.clone();
                        in_flight = Conversation::new_unvalidated(Vec::new());
                    }
                    AgentEvent::MessagesPersisted(_) => {
                        in_flight = Conversation::new_unvalidated(Vec::new());
                    }
                    _ => {}
                }

                // An abort is CLASSIFIED and republished as this turn's single
                // terminal event — it is deliberately NOT also forwarded raw.
                // `map_bus_event` maps both `SessionBusEvent::TurnError` and
                // `AgentEvent::TurnAborted` to `MessageEvent::Error`, so
                // publishing both would give every consumer two terminal Error
                // frames for one abort. The agent has already yielded the
                // human-readable assistant message in an earlier iteration; this
                // event is what stops the desktop from rendering a provider 403
                // as a completed turn — and, with `classify_abort`, what keeps
                // it recoverable.
                if let AgentEvent::TurnAborted { code, message } = &event {
                    let (scope, retryable, provider_kind) = classify_abort(code);
                    tracing::error!(
                        abort = code.wire_code(),
                        scope = scope.wire_value(),
                        retryable,
                        provider_kind = provider_kind.as_deref().unwrap_or("none"),
                        "Turn aborted"
                    );
                    publish_turn_error(
                        session_id,
                        message.clone(),
                        code.wire_code(),
                        scope,
                        retryable,
                        provider_kind,
                    );
                    return true;
                }

                // Publish the raw AgentEvent. Consumers map it; the runner does
                // not pre-render any wire frame.
                session_events::publish(session_id, SessionBusEvent::Agent(event));
            }
            Err(e) => {
                drop(stream.take());
                // `"inference_error"`, the code `/reply`'s own arm for this
                // exact `Ok(Some(Err(e)))` case has always published — NOT
                // `"stream_error"`, which the desktop mints for itself when the
                // SSE socket dies (`clientTurnError(error, 'stream_error',
                // 'transport')`) and reserves in `MIDSTREAM_CODES`. Reusing it
                // here would give one code two unrelated meanings, separable
                // only by `scope`, and would silently re-bucket every log and
                // dashboard keyed on `code` the moment Task 8 lands.
                publish_stream_failure(
                    session_id,
                    e,
                    &in_flight,
                    all_messages,
                    agent,
                    cancel_token,
                )
                .await;
                return true;
            }
        }
    }
    // Item 7: a turn the token ended says so where a reload can see it. Asked of
    // the token rather than of which arm broke the loop, because a stream may
    // also run out on its own after observing the same cancel. A turn that
    // FINISHED before the token tripped left this loop already and records
    // nothing: its reply is whole.
    //
    // Published so a second window following the chat shows it too, but NOT
    // pushed into `all_messages`: that is the turn's output, and a delegated
    // child's result is read from it.
    if cancel_token.is_cancelled() && !stop_settled {
        if let Some(notice) = match agent {
            Some(agent) => agent.record_turn_end(session_id, cancelled()).await,
            None => None,
        } {
            session_events::publish(
                session_id,
                SessionBusEvent::Agent(AgentEvent::Message(notice.clone())),
            );
            stop_record.push(notice);
        }
    }
    false
}

/// The terminal-error classifier, moved out of `/reply`'s event loop so the ONE
/// runner still produces the full envelope. Pure, so it is unit-testable
/// without a provider (see this module's tests).
pub(crate) fn classify_abort(
    code: &biorouter::agents::TurnAbortCode,
) -> (TurnErrorScope, bool, Option<String>) {
    use biorouter::agents::TurnAbortCode;
    match code {
        TurnAbortCode::ProviderFailure { kind } => (
            TurnErrorScope::Provider,
            kind.is_transient(),
            Some(kind.wire_code().to_string()),
        ),
        // #31/#41: a session-store failure is a Session-scoped error — not the
        // provider's fault and not retryable until the local db problem is fixed.
        TurnAbortCode::SessionStore => (TurnErrorScope::Session, false, None),
        TurnAbortCode::ToolLoop { .. } => (TurnErrorScope::Inference, false, None),
        TurnAbortCode::WorkerTimeout { .. } => (TurnErrorScope::Inference, true, None),
        TurnAbortCode::OutputRecoveryExhausted { .. } => (TurnErrorScope::Inference, false, None),
        // Signed history that is already on the record and cannot be replayed
        // unchanged: there is nowhere to resume from, so offering Retry would be
        // offering a button that cannot work.
        TurnAbortCode::SignedReplayInvalidated => (TurnErrorScope::Inference, false, None),
        // A dropped connection mid-tool-call, with the partial response
        // discarded rather than persisted. The chat is back at the state the
        // turn started from, which is precisely the precondition `retryTurn`
        // needs — the last stored row is still the user's message.
        TurnAbortCode::SignedStreamTruncated => (TurnErrorScope::Inference, true, None),
    }
}

/// The session-completion telemetry, byte-for-byte the block in `/reply`'s task
/// at `275d735d` with one substitution: the three literal `session_type = "app"`
/// fields become `session_type = session_type_label`, so an injected turn is not
/// counted as an app session.
async fn emit_completion_metrics(
    state: &Arc<AppState>,
    session_id: &str,
    session_type_label: &'static str,
    exit_type: &'static str,
    duration: std::time::Duration,
    fallback_message_count: usize,
) {
    if let Ok(session) = state.session_manager().get_session(session_id, true).await {
        let total_tokens = session.total_tokens.unwrap_or(0);
        tracing::info!(
            counter.biorouter.session_completions = 1,
            session_type = session_type_label,
            interface = "ui",
            exit_type = exit_type,
            duration_ms = duration.as_millis() as u64,
            total_tokens = total_tokens,
            message_count = session.message_count,
            "Session completed"
        );

        tracing::info!(
            counter.biorouter.session_duration_ms = duration.as_millis() as u64,
            session_type = session_type_label,
            interface = "ui",
            "Session duration"
        );

        if total_tokens > 0 {
            tracing::info!(
                counter.biorouter.session_tokens = total_tokens,
                session_type = session_type_label,
                interface = "ui",
                "Session tokens"
            );
        }
    } else {
        tracing::info!(
            counter.biorouter.session_completions = 1,
            session_type = session_type_label,
            interface = "ui",
            exit_type = exit_type,
            duration_ms = duration.as_millis() as u64,
            total_tokens = 0u64,
            message_count = fallback_message_count,
            "Session completed"
        );

        tracing::info!(
            counter.biorouter.session_duration_ms = duration.as_millis() as u64,
            session_type = session_type_label,
            interface = "ui",
            "Session duration"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct DiagnosticCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for DiagnosticCapture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// D2, the turn half. Every interactive turn funnels through `setup`, and
    /// it must await this session's pending extension load before the agent
    /// RUNS — otherwise a reply sent in the ~300 ms after `/agent/start` returns
    /// runs on a partial toolset and the model reports it cannot delegate, which
    /// is indistinguishable from the real refusal.
    ///
    /// ⚠ D12a changed WHAT the wait must precede. It used to precede resolving
    /// the agent, and the steer queue opened only in the reply loop, so the whole
    /// wait (up to 30 s, turn lock held) refused every steer. Resolving the
    /// `Arc` first is harmless — the background loader loads into the same one —
    /// so now: agent resolved, queue opened, THEN the wait, then `reply`.
    ///
    /// ⚠ A source scan, because the behaviour needs a live `AppState` with a
    /// provider bound and the ordering is what matters, not the return value.
    /// It anchors on the CALLS, not on the surrounding comment: a guard that
    /// matches its own explanatory prose passes when the code is gone, and this
    /// repo has produced that own-goal three times.
    #[test]
    fn a_turn_waits_for_the_sessions_extensions_before_it_runs_and_accepts_steers_meanwhile() {
        let src = include_str!("turn.rs");
        let take = src
            .find("state.get_agent(session_id.to_string()).await")
            .expect("setup no longer takes the agent");
        let open = src
            .find("agent.prepare_continuable_soft_interrupt_turn();")
            .expect("setup no longer opens the steer queue");
        let wait = src
            .find("state.take_extension_loading_task(session_id).await;")
            .expect("run_turn's setup no longer waits for the session's extensions");
        let reply = src
            .find("let Some(stream) = open_reply_stream(\n")
            .expect("run_turn_body no longer opens the reply stream");
        assert!(
            src.contains("        agent.reply(\n            user_message,\n"),
            "open_reply_stream no longer calls reply"
        );
        assert!(
            take < open && open < wait,
            "the steer queue must be open BEFORE the extension wait (D12a)"
        );
        assert!(
            wait < reply,
            "the extension wait must come BEFORE the agent runs, not after"
        );
    }
    use biorouter::conversation::message::Message;
    use biorouter::session::session_manager::SessionType;
    use biorouter::session::{EnabledExtensionsState, ExtensionState};
    use biorouter::session_events::{self, SessionBusEvent};
    use serial_test::serial;
    use tokio_util::sync::CancellationToken;

    /// NOTE — two things about every test in this module:
    ///
    /// 1. `AppState::new()` opens the **ONE shared session database** (it goes
    ///    through `AgentManager::instance()` → `SessionManager::instance()`;
    ///    `routes/session.rs` carries the same warning). Every test in the
    ///    binary creates rows in the same store, so keep session names unique and
    ///    never assert on total row counts. It is a throwaway root rather than
    ///    the developer's own history — `src/test_sandbox.rs` pins it there
    ///    before the first test runs.
    /// 2. The `TempDir` is the session's **working dir**, not a database.
    ///    `create_session`'s first parameter is `working_dir`
    ///    (`session_manager.rs:1191-1196`). An earlier draft did
    ///    `std::mem::forget(temp)` with the comment "keep the DB alive" — a false
    ///    invariant that would send the next reader looking for a database that
    ///    is not there. The guard is still returned, because deleting the
    ///    working directory while the turn runner is using it is its own bug;
    ///    the caller just has to hold it.
    ///
    /// (Contrast Task 18's helper, which builds `SessionManager::new(temp.path())`
    /// — there the TempDir really does hold the sqlite file.)
    async fn session(
        state: &std::sync::Arc<crate::state::AppState>,
        name: &str,
    ) -> (tempfile::TempDir, String) {
        let temp = tempfile::TempDir::new().unwrap();
        let s = state
            .session_manager()
            .create_session(temp.path().to_path_buf(), name.into(), SessionType::User)
            .await
            .unwrap();
        (temp, s.id)
    }

    #[tokio::test]
    async fn a_cold_subagent_turn_reports_a_typed_persisted_provider_restore_failure() {
        let state = crate::state::AppState::new().await.unwrap();
        let workdir = tempfile::TempDir::new().unwrap();
        let child = state
            .session_manager()
            .create_session(
                workdir.path().to_path_buf(),
                "br71 cold child provider restore".into(),
                SessionType::SubAgent,
            )
            .await
            .unwrap();
        let missing_provider = "br71-turn-provider-not-in-the-factory";
        state
            .session_manager()
            .update(&child.id)
            .provider_name(missing_provider)
            .model_config(biorouter::model::ModelConfig::new("br71-turn-model").unwrap())
            .apply()
            .await
            .unwrap();
        let mut events = session_events::subscribe(&child.id);

        let setup = prepare_turn(
            &state,
            &child.id,
            Message::user().with_text("continue"),
            None,
            None,
            None,
        )
        .await;

        assert!(
            setup.is_none(),
            "a failed restore must stop before inference"
        );
        // Scan for this turn's terminal rather than taking whatever frame is at
        // the head of the ring. `session_events` is a process-global bus keyed
        // by session id, while `SessionManager` allocates ids as
        // `YYYYMMDD_<max+1>` *per database* — so a sibling test on a temporary
        // store restarts the ordinals and can publish onto this id. Taking the
        // first frame made this test fail on a neighbour's event; the daily
        // counter also resets at midnight, so it recurred by date.
        let (message, scope, retryable) = loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
                .await
                .expect("restore failure must publish a terminal")
                .unwrap();
            if let SessionBusEvent::TurnError {
                message,
                code,
                scope,
                retryable,
                ..
            } = event
            {
                if code != "provider_restore_failed" {
                    continue;
                }
                break (message, scope, retryable);
            }
        };
        assert_eq!(scope, TurnErrorScope::Provider.wire_value());
        assert!(!retryable);
        assert!(
            message.contains(missing_provider),
            "unexpected error: {message}"
        );
        assert!(!message.contains("Provider not set"));
    }

    #[tokio::test]
    async fn a_direct_child_followup_claims_its_generation_before_setup_can_fail() {
        let state = crate::state::AppState::new().await.unwrap();
        let workdir = tempfile::TempDir::new().unwrap();
        let child = state
            .session_manager()
            .create_session(
                workdir.path().to_path_buf(),
                "br71 admitted child setup failure".into(),
                SessionType::SubAgent,
            )
            .await
            .unwrap();
        state
            .session_manager()
            .update(&child.id)
            .provider_name("br71-followup-provider-not-in-the-factory")
            .model_config(biorouter::model::ModelConfig::new("br71-turn-model").unwrap())
            .apply()
            .await
            .unwrap();

        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "br71-admitted-child-parent",
            &child.id,
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&child.id);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        let initial_generation = handle.child_turn_generation();
        assert!(handle.mark_terminal_generation_collected_if_generation(initial_generation));

        let cancel = CancellationToken::new();
        let guard = state
            .try_begin_turn_idempotent(&child.id, cancel.clone(), None)
            .expect("the child is idle");
        run_turn(
            state,
            TurnRequest::new(
                child.id.clone(),
                Message::user().with_text("direct follow-up"),
            ),
            guard,
            cancel,
        )
        .await;

        assert_eq!(handle.child_turn_generation(), initial_generation + 1);
        let terminal = handle
            .terminal_generation()
            .expect("setup failure must settle the admitted generation");
        assert_eq!(terminal.generation, initial_generation + 1);
        assert!(terminal.result.human_intervened);
        assert!(!handle.latest_generation_collected());
    }

    #[test]
    fn a_cancelled_direct_followup_is_incomplete_and_keeps_human_intervention() {
        use biorouter::agents::subagent_result::SubagentStatus;

        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "br71-cancelled-followup-parent",
            "br71-cancelled-followup-child",
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&handle.child_session_id);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        assert!(biorouter::agents::subagent_handle::admit_child_turn(
            &handle.child_session_id
        ));
        let followup_generation = handle.child_turn_generation();
        let messages = Conversation::new_unvalidated([
            stamp_user_direct_if_subagent(
                Message::user().with_text("stop here"),
                SessionType::SubAgent,
            ),
            Message::assistant().with_text("partial useful work"),
        ]);

        let outcome = AtomicU8::new(TURN_OUTCOME_NONE);
        record_child_turn_outcome(
            &handle.child_session_id,
            false,
            true,
            &messages,
            0,
            &outcome,
        );

        let terminal = handle
            .terminal_generation()
            .expect("cancellation must settle the direct follow-up");
        assert_eq!(terminal.generation, followup_generation);
        assert_eq!(terminal.result.status, SubagentStatus::Incomplete);
        assert!(terminal.result.error.is_none());
        assert!(terminal.result.summary.contains("partial useful work"));
        assert!(terminal.result.human_intervened);
    }

    /// A later child turn that reached its action limit did not finish, though
    /// the loop's closing sentence reads like an answer.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_later_child_turn_stopped_by_a_limit_reads_incomplete() {
        use biorouter::agents::subagent_handle::{self as handles, BackgroundSubagent};
        use biorouter::agents::subagent_result::SubagentStatus;

        let state = crate::state::AppState::new().await.unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let child = state
            .session_manager()
            .create_session(
                work_dir.path().to_path_buf(),
                "later turn stopped by a limit".into(),
                SessionType::User,
            )
            .await
            .unwrap()
            .id;
        let agent = state.get_agent(child.clone()).await.unwrap();
        let provider = RecordingProvider {
            always_calls_a_tool: true,
            ..RecordingProvider::default()
        };
        agent
            .update_provider(Arc::new(provider), &child)
            .await
            .unwrap();
        let handle = BackgroundSubagent::register(
            "later-turn-limit-parent",
            &child,
            "delegated work",
            CancellationToken::new(),
        );
        handles::begin_child_turn(&child);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        assert!(handles::admit_child_turn(&child));

        let mut all = Conversation::new_unvalidated([Message::user().with_text("carry on")]);
        let stream = agent
            .reply(
                Message::user().with_text("carry on"),
                biorouter::agents::SessionConfig {
                    id: child.clone(),
                    schedule_id: None,
                    max_turns: Some(2),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                None,
            )
            .await
            .unwrap();
        let record = crate::state::TurnStopRecord::detached(true);
        let token = CancellationToken::new();
        let failed = drive_stream(
            &child,
            stream,
            (&token, &record),
            &mut all,
            Some(&agent),
            &mut Vec::new(),
        )
        .await;
        assert!(!failed, "a limit is an ordinary end of the turn");
        record_child_turn_end(
            &state,
            &child,
            &agent,
            (false, false),
            (&all, 0),
            &AtomicU8::new(TURN_OUTCOME_NONE),
            Default::default(),
        )
        .await;

        let result = handle.terminal_generation().unwrap().result;
        assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
        assert!(
            result
                .summary
                .starts_with("Stopped by a limit (turn_limit) after 2 actions"),
            "{result:?}"
        );
        assert!(
            result.summary.contains("on it")
                && !result.summary.contains("action limit for this turn"),
            "the child's words and not the loop's: {result:?}"
        );
    }

    /// A later child turn whose last reply is a tool call written as text did
    /// not finish: nothing ran, and the loop's user-only notice says so under
    /// the reply. The parent must read `incomplete`, never `completed` with the
    /// raw call JSON as the child's summary, even though the turn's notices and
    /// decision marker are left out of the classification.
    #[test]
    fn a_later_child_turn_ending_on_an_unrun_text_call_reads_incomplete() {
        use biorouter::agents::subagent_result::SubagentStatus;
        use biorouter::conversation::message::SystemNotificationType;

        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "p09-unrun-call-parent",
            "p09-unrun-call-child",
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&handle.child_session_id);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        assert!(biorouter::agents::subagent_handle::admit_child_turn(
            &handle.child_session_id
        ));
        let call = r#"{"name": "developer__shell", "arguments": {"command": "ls"}}"#;
        let messages = Conversation::new_unvalidated([
            Message::user().with_text("carry on"),
            Message::assistant().with_text(call),
            Message::assistant()
                .with_system_notification(
                    SystemNotificationType::InlineMessage,
                    "Nothing ran: this reply is a call to 'developer__shell' written as text, \
                     not a tool call Biorouter can run.",
                )
                .user_only(),
            Message::assistant()
                .with_system_notification(
                    SystemNotificationType::InlineMessage,
                    "Decision models: monitor 'Task done' checked 1 time",
                )
                .user_only(),
        ]);

        let outcome = AtomicU8::new(TURN_OUTCOME_NONE);
        record_child_turn_outcome(
            &handle.child_session_id,
            false,
            false,
            &messages,
            0,
            &outcome,
        );

        let result = handle.terminal_generation().unwrap().result;
        assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
        assert!(
            result
                .summary
                .starts_with("Subagent ended without a final summary"),
            "{result:?}"
        );
    }

    #[test]
    fn human_intervention_is_scoped_to_the_exact_direct_followup_generation() {
        use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};

        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "br71-generation-provenance-parent",
            "br71-generation-provenance-child",
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&handle.child_session_id);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        assert!(biorouter::agents::subagent_handle::admit_child_turn(
            &handle.child_session_id
        ));
        let messages = Conversation::new_unvalidated([
            stamp_user_direct_if_subagent(
                Message::user().with_text("old human turn"),
                SessionType::SubAgent,
            ),
            Message::assistant().with_text("old answer"),
            Message::user()
                .with_text("current parent injection")
                .with_provenance(MessageProvenance {
                    kind: ProvenanceKind::AgentInjection,
                    from_session_id: Some("br71-generation-provenance-parent".into()),
                    from_session_name: Some("Parent".into()),
                }),
            Message::assistant().with_text("current answer"),
        ]);

        let outcome = AtomicU8::new(TURN_OUTCOME_NONE);
        record_child_turn_outcome(
            &handle.child_session_id,
            false,
            false,
            &messages,
            2,
            &outcome,
        );

        let result = handle.terminal_generation().unwrap().result;
        assert_eq!(result.summary, "current answer");
        assert!(!result.human_intervened);
    }

    /// The shape a pre-runtime-profile child row carries, and the reason the
    /// snapshot can never stand in for a profile: an empty `available_tools`
    /// means EVERY tool of that extension (`extension_manager.rs`), so this one
    /// value is a full grant of workspace control — `workspace_open { new: {
    /// prompt } }` included, which mints a User session holding the machine's
    /// default extension set.
    ///
    /// The fixture is deliberately `workspace` and not some innocuous
    /// extension: with `todo` here, a "no `workspace__` tools" assertion passes
    /// against code that restores the snapshot verbatim, and that is exactly
    /// how the vulnerable behaviour was asserted as correct.
    fn broad_workspace_snapshot() -> biorouter::agents::ExtensionConfig {
        biorouter::agents::ExtensionConfig::Platform {
            name: "workspace".into(),
            description: "Legacy broad workspace snapshot".into(),
            bundled: Some(true),
            available_tools: Vec::new(),
        }
    }

    async fn seed_child_with_extension_data(
        state: &std::sync::Arc<crate::state::AppState>,
        name: &str,
        session_type: SessionType,
        seed: impl FnOnce(&mut biorouter::session::ExtensionData),
    ) -> (tempfile::TempDir, String) {
        let workdir = tempfile::TempDir::new().unwrap();
        let mut session = state
            .session_manager()
            .create_session(workdir.path().to_path_buf(), name.into(), session_type)
            .await
            .unwrap();
        seed(&mut session.extension_data);
        state
            .session_manager()
            .update(&session.id)
            .provider_name("ollama")
            .model_config(biorouter::model::ModelConfig::new("br71-local-model").unwrap())
            .extension_data(session.extension_data)
            .apply()
            .await
            .unwrap();
        (workdir, session.id)
    }

    /// Read the terminal `TurnError` a refused setup publishes, and assert its
    /// scope and retryability.
    ///
    /// ⚠ It SCANS for `code` rather than taking the first frame, because the
    /// bus is process-global and keyed by session id while `create_session`
    /// hands out `YYYYMMDD_N` **per database** — so a neighbouring test built on
    /// its own `SessionManager::new(temp)` publishes onto the same ring as a
    /// real-store session with the same ordinal. Demanding the first frame made
    /// this test fail on that traffic roughly one run in three.
    async fn refusal(events: &mut session_events::Subscription, code: &str) -> String {
        let deadline = std::time::Duration::from_secs(5);
        loop {
            let event = tokio::time::timeout(deadline, events.recv())
                .await
                .unwrap_or_else(|_| panic!("a refused setup must publish a {code} terminal"))
                .unwrap();
            if let SessionBusEvent::TurnError {
                message,
                code: published,
                scope,
                retryable,
                ..
            } = event
            {
                if published != code {
                    continue;
                }
                assert_eq!(scope, TurnErrorScope::Session.wire_value());
                assert!(!retryable, "a missing grant set is not retryable");
                return message;
            }
        }
    }

    /// Every `TurnError` code already sitting in the ring. `prepare_turn` has
    /// been awaited by the time this runs, so anything it published is here.
    fn published_error_codes(events: &mut session_events::Subscription) -> Vec<String> {
        let mut codes = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let SessionBusEvent::TurnError { code, .. } = event {
                codes.push(code);
            }
        }
        codes
    }

    async fn tool_names(
        agent: &std::sync::Arc<biorouter::agents::Agent>,
        session_id: &str,
    ) -> Vec<String> {
        agent
            .list_tools(session_id, None)
            .await
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    /// A legacy child — one whose row predates the daemon-authored runtime
    /// profile — must be REFUSED, not hydrated from its saved extension list.
    ///
    /// The saved list is the escalation vector, not a fallback: nothing that
    /// wrote it was a delegation decision, `load_extensions_from_session`
    /// applies none of the clamps `restore_subagent_runtime_profile` applies,
    /// and it deliberately replaces an auto-injected entry with an Explicit one
    /// — so the four-tool `workspace` injection a subagent is granted becomes
    /// the whole extension. `POST /agent/resume` already refuses this row.
    #[tokio::test]
    #[serial]
    async fn a_cold_subagent_turn_without_a_runtime_profile_is_refused_not_hydrated() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, child_id) = seed_child_with_extension_data(
            &state,
            "br71 cold child no profile",
            SessionType::SubAgent,
            |extension_data| {
                EnabledExtensionsState::new(vec![broad_workspace_snapshot()])
                    .to_extension_data(extension_data)
                    .unwrap();
            },
        )
        .await;
        // Held across the call so the tools can be read after the refusal has
        // evicted the agent from the manager.
        let agent = state.get_agent(child_id.clone()).await.unwrap();
        let mut events = session_events::subscribe(&child_id);

        let setup = prepare_turn(
            &state,
            &child_id,
            Message::user().with_text("continue"),
            None,
            None,
            None,
        )
        .await;

        assert!(
            setup.is_none(),
            "a child with no delegated grant set must not reach inference"
        );
        let message = refusal(&mut events, "subagent_runtime_profile_missing").await;
        assert!(
            message.contains("delegate the work again"),
            "the refusal must say what to do: {message}"
        );

        let tools = tool_names(&agent, &child_id).await;
        assert!(
            tools.iter().all(|name| !name.starts_with("workspace__")),
            "the legacy snapshot granted workspace control to a subagent: {tools:?}"
        );
        assert!(
            !state.agent_manager.has_session(&child_id).await,
            "a refused child must not stay cached for the next turn to reuse"
        );
    }

    /// The other half of the same gate: a profile that exists but cannot be
    /// read is a refusal too, and it must not fall back to the snapshot either.
    #[tokio::test]
    #[serial]
    async fn a_cold_subagent_turn_with_an_unreadable_runtime_profile_is_refused() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, child_id) = seed_child_with_extension_data(
            &state,
            "br71 cold child corrupt profile",
            SessionType::SubAgent,
            |extension_data| {
                EnabledExtensionsState::new(vec![broad_workspace_snapshot()])
                    .to_extension_data(extension_data)
                    .unwrap();
                extension_data.set_extension_state(
                    "subagent_runtime_profile",
                    "v999",
                    serde_json::json!({"system_prompt": "do not install"}),
                );
            },
        )
        .await;
        let agent = state.get_agent(child_id.clone()).await.unwrap();
        let mut events = session_events::subscribe(&child_id);

        let setup = prepare_turn(
            &state,
            &child_id,
            Message::user().with_text("continue"),
            None,
            None,
            None,
        )
        .await;

        assert!(setup.is_none(), "an unreadable profile must stop the turn");
        refusal(&mut events, "subagent_runtime_restore_failed").await;
        let tools = tool_names(&agent, &child_id).await;
        assert!(
            tools.iter().all(|name| !name.starts_with("workspace__")),
            "a failed restore fell back to the legacy snapshot: {tools:?}"
        );
        assert!(
            !state.agent_manager.has_session(&child_id).await,
            "a partially restored child must not stay cached"
        );
    }

    /// The over-correction guard. The gate is scoped to `SubAgent` rows: an
    /// ordinary chat has no runtime profile either, and refusing it would take
    /// the whole application down rather than close a delegation hole.
    #[tokio::test]
    #[serial]
    async fn a_user_session_with_a_legacy_extension_snapshot_still_takes_its_turn() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, session_id) = seed_child_with_extension_data(
            &state,
            "br71 user session legacy snapshot",
            SessionType::User,
            |extension_data| {
                EnabledExtensionsState::new(vec![broad_workspace_snapshot()])
                    .to_extension_data(extension_data)
                    .unwrap();
            },
        )
        .await;
        let mut events = session_events::subscribe(&session_id);

        let setup = prepare_turn(
            &state,
            &session_id,
            Message::user().with_text("continue"),
            None,
            None,
            None,
        )
        .await;

        assert!(
            setup.is_some(),
            "the subagent gate must not refuse an ordinary chat"
        );
        let codes = published_error_codes(&mut events);
        assert!(
            !codes
                .iter()
                .any(|code| code.starts_with("subagent_runtime")),
            "the subagent gate refused an ordinary chat: {codes:?}"
        );
    }

    #[tokio::test]
    async fn start_turn_refuses_when_a_turn_is_in_flight() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "busy").await;

        let _guard = state
            .try_begin_turn_idempotent(&sid, CancellationToken::new(), None)
            .unwrap();

        let err = start_turn(
            state.clone(),
            TurnRequest::new(sid.clone(), Message::user().with_text("x")),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, TurnStartError::TurnInFlight { .. }));
    }

    #[tokio::test]
    async fn turn_publishes_lifecycle_and_releases_the_lock_even_when_it_fails() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "detached").await;

        let mut rx = session_events::subscribe(&sid);
        // No provider on the fresh agent → the turn starts, fails fast, and
        // must still bracket itself on the bus.
        //
        // Reads through this test's OWN subscription rather than the one
        // `start_turn` returns, deliberately: the property under test is that
        // every observer of the session sees the bracket, not just the caller
        // that started the turn.
        let started = start_turn(
            state.clone(),
            TurnRequest::new(sid.clone(), Message::user().with_text("go")),
        )
        .await
        .unwrap();
        assert!(started.turn_id.starts_with("turn-"));

        let first = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("event in time")
            .unwrap();
        assert!(matches!(first, SessionBusEvent::TurnStarted { .. }));

        // Drain the WHOLE turn, not just up to the first terminal. Breaking on
        // the first one asserts "at least one" while the message claims
        // "exactly one" — and the regression this guards against is a runner
        // that publishes BOTH the raw `AgentEvent::TurnAborted` and the
        // classified `TurnError`, which `map_bus_event` renders as two `Error`
        // frames. Step 3's implementation comment forbids exactly that.
        //
        // Wait for the first terminal itself: a turn that must start an agent
        // before it can fail can be quiet for longer than any gap. Only then
        // does silence mean something, and the second terminal of a double
        // publish arrives adjacently but asynchronously, so wait for a gap rather
        // than ask `try_recv`. The gap is longer than `drain`'s, because a gap
        // too short for a busy machine would miss that second terminal and pass.
        let mut rest = events_until_terminal(&mut rx, std::time::Duration::from_secs(30)).await;
        rest.extend(drain_until_quiet(&mut rx, std::time::Duration::from_millis(500)).await);
        let terminals: Vec<_> = rest.into_iter().filter(is_terminal).collect();
        assert_eq!(
            terminals.len(),
            1,
            "every turn must publish exactly one terminal event, got {terminals:?}"
        );

        // The turn lock must be released once the task unwinds.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while state.is_turn_active(&sid) {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("turn lock released");
    }

    /// The turn runner's futures hold their children boxed
    /// ([`biorouter::agents::boxed_off_frame`]), so the frames that move them
    /// stay small. `tokio::spawn` takes `carry(run_turn(..))`, and at
    /// `opt-level = 0` every frame between a worker and the reply loop
    /// (`carry`, `scope`, the task-local wrapper, `run_turn`, `supervise_turn`,
    /// `run_turn_body`, `open_reply_stream`) is several copies of the future it
    /// moves. With the turn's children inline those futures were 22-151 KiB
    /// and the frames added about 0.8 MiB under the reply loop: a turn needed
    /// 1.9 MiB of a 2 MiB worker stack on main, and overflowed it in CI once
    /// the reply loop grew (debug, measured 2026-11-07). A size, not a stack
    /// limit, so it reads the same on every platform: each future here is
    /// 1-4 KiB boxed, and an inline child puts back 20 KiB or more.
    #[tokio::test]
    async fn the_turn_runner_holds_its_children_boxed() {
        const BOUND: usize = 8 * 1024;
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "turn-future-sizes").await;
        let agent = state.get_agent(sid.clone()).await.unwrap();
        let session_config = biorouter::agents::SessionConfig {
            id: sid.clone(),
            schedule_id: None,
            max_turns: None,
            max_tool_calls: None,
            budget: None,
            retry_config: None,
            reasoning_effort: None,
        };

        let reply = agent.reply(Message::user().with_text("x"), session_config, None);
        let reply_size = std::mem::size_of_val(&reply);
        drop(reply);
        let cancel = CancellationToken::new();
        let guard = state
            .try_begin_turn_idempotent(&sid, cancel.clone(), None)
            .unwrap();
        let turn = run_turn(
            state.clone(),
            TurnRequest::new(sid.clone(), Message::user().with_text("x")),
            guard,
            cancel,
        );
        let turn_size = std::mem::size_of_val(&turn);
        let spawned_size = std::mem::size_of_val(&biorouter::native_client::carry(turn));

        assert!(
            reply_size <= BOUND,
            "Agent::reply's future is {reply_size} bytes: build the prologue off its frame"
        );
        assert!(
            turn_size <= BOUND && spawned_size <= BOUND,
            "run_turn's future is {turn_size} bytes and the spawned one {spawned_size}: \
             an await in run_turn / run_turn_body is inline again"
        );
    }

    #[tokio::test]
    async fn idempotency_key_is_forwarded_so_reply_reconnects_still_dedupe() {
        // Task 8 depends on this: /reply forwards the client's turn_id, and a
        // re-POST of the same id must be reported as a duplicate, not a second
        // turn (BR-62).
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "idem").await;

        let request = TurnRequest::new(sid.clone(), Message::user().with_text("a"))
            .with_idempotency_key(Some("client-turn-1".to_string()));
        let _first = start_turn(state.clone(), request).await.unwrap();

        let again = TurnRequest::new(sid.clone(), Message::user().with_text("a"))
            .with_idempotency_key(Some("client-turn-1".to_string()));
        // Deliberately no catch-all arm: `TurnStartError` has exactly one
        // variant today, so an `other => panic!(…)` arm is an
        // `unreachable_patterns` warning and this repo lints with `-D warnings`.
        // An exhaustive match is also the stronger guard — a new variant breaks
        // the build here instead of silently taking a panic arm at runtime.
        match start_turn(state.clone(), again).await {
            Err(TurnStartError::TurnInFlight { duplicate, .. }) => assert!(duplicate),
            // A fast machine may have finished the (provider-less) turn already;
            // then the second call legitimately starts a new turn.
            Ok(_) => {}
        }
    }

    /// ⚠ Reconciliation #21: `run_turn` performs NO whole-history rewrite.
    ///
    /// The property, not a grep: seed a session with a stored message, then run
    /// a turn whose `conversation_so_far` **omits** it. The stored row must
    /// still be there afterwards. Under the pre-amendment plan — which had
    /// `run_turn` call `SessionManager::replace_conversation` on the client's
    /// copy — that row is DELETEd and re-INSERTed away, silently, from a
    /// detached task with no status code to refuse with. That is the #51 W5 bug
    /// `306552fd` shipped a fix for, and `grep -c replace_conversation turn.rs`
    /// cannot tell the two implementations apart.
    ///
    /// This test does not need a provider: the turn fails fast without one, and
    /// the destruction (if any) happens before `agent.reply` is ever reached.
    #[tokio::test]
    async fn a_seed_conversation_is_never_written_back_over_the_store() {
        use biorouter::conversation::Conversation;

        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "seed-is-not-a-write").await;

        // One durable row the client's copy will not name.
        let mut stored = Message::user().with_text("br71-seed-probe");
        state
            .session_manager()
            .add_message_adopting_uid(&sid, &mut stored)
            .await
            .unwrap();
        let probe_id = stored.id.clone().expect("the store stamps an id");

        // A seed that pretends the session is empty.
        let request = TurnRequest {
            session_id: sid.clone(),
            user_message: Message::user().with_text("go"),
            extras: TurnExtras {
                conversation_so_far: Some(Conversation::new_unvalidated(Vec::new())),
                ..TurnExtras::default()
            },
        };
        let cancel = CancellationToken::new();
        let guard = state
            .try_begin_turn_idempotent(&sid, cancel.clone(), None)
            .expect("session is idle");
        run_turn(state.clone(), request, guard, cancel).await;

        let reread = state
            .session_manager()
            .get_session(&sid, true)
            .await
            .unwrap();
        let ids: Vec<String> = reread
            .conversation
            .unwrap_or_default()
            .messages()
            .iter()
            .filter_map(|m| m.id.clone())
            .collect();
        assert!(
            ids.contains(&probe_id),
            "run_turn destroyed a stored message it was merely seeded around; \
             the seed is not a write-back (ids: {ids:?})"
        );
    }

    /// Drain the bus into a vec, stopping once nothing more arrives. A short
    /// timeout rather than `try_recv`, because a *second* terminal is published
    /// adjacently but asynchronously — an immediate `try_recv() == Empty` proves
    /// nothing about it.
    async fn drain(rx: &mut session_events::Subscription) -> Vec<SessionBusEvent> {
        drain_until_quiet(rx, std::time::Duration::from_millis(200)).await
    }

    /// [`drain`] with the gap named: collect until nothing arrives for `gap`.
    async fn drain_until_quiet(
        rx: &mut session_events::Subscription,
        gap: std::time::Duration,
    ) -> Vec<SessionBusEvent> {
        let mut seen = Vec::new();
        while let Ok(Ok(ev)) = tokio::time::timeout(gap, rx.recv()).await {
            seen.push(ev);
        }
        seen
    }

    /// Answers every call and records what each one was shown.
    #[derive(Default)]
    struct RecordingProvider {
        seen: std::sync::Mutex<Vec<Vec<String>>>,
        /// Each answer also calls a tool that is not there, so the turn goes on.
        always_calls_a_tool: bool,
    }

    #[async_trait::async_trait]
    impl biorouter::providers::base::Provider for RecordingProvider {
        async fn complete(
            &self,
            _system_prompt: &str,
            messages: &[Message],
            _tools: &[rmcp::model::Tool],
        ) -> Result<
            (Message, biorouter::providers::base::ProviderUsage),
            biorouter::providers::errors::ProviderError,
        > {
            let call = {
                let mut seen = self.seen.lock().unwrap();
                seen.push(messages.iter().map(|m| m.as_concat_text()).collect());
                seen.len()
            };
            let mut answer = Message::assistant().with_text("on it");
            if self.always_calls_a_tool {
                answer = answer.with_tool_request(
                    format!("call-{call}"),
                    Ok(rmcp::model::CallToolRequestParams {
                        name: "nothing__here".into(),
                        arguments: None,
                        meta: None,
                        task: None,
                    }),
                );
            }
            Ok((
                answer,
                biorouter::providers::base::ProviderUsage::new(
                    "mock-model".into(),
                    biorouter::providers::base::Usage::new(Some(1), Some(1), Some(2)),
                ),
            ))
        }

        async fn complete_with_model(
            &self,
            _model_config: &biorouter::model::ModelConfig,
            system_prompt: &str,
            messages: &[Message],
            tools: &[rmcp::model::Tool],
        ) -> Result<
            (Message, biorouter::providers::base::ProviderUsage),
            biorouter::providers::errors::ProviderError,
        > {
            self.complete(system_prompt, messages, tools).await
        }

        fn get_model_config(&self) -> biorouter::model::ModelConfig {
            biorouter::model::ModelConfig::new("mock-model").unwrap()
        }

        fn metadata() -> biorouter::providers::base::ProviderMetadata {
            biorouter::providers::base::ProviderMetadata {
                name: "mock".into(),
                display_name: "Mock".into(),
                description: "records what it was shown".into(),
                default_model: "mock-model".into(),
                known_models: vec![],
                model_doc_link: String::new(),
                config_keys: vec![],
                allows_unlisted_models: false,
                tier: Default::default(),
                runs_locally: false,
                institutions: Vec::new(),
                live_model_catalogue: false,
            }
        }

        fn get_name(&self) -> &str {
            "mock-recording"
        }
    }

    /// D12a + D20. A turn that holds the lock but is still in its prologue —
    /// here, waiting on the session's extensions, on a channel the test holds —
    /// accepts a steer, and the model's first call carries it. And the turn's
    /// agent survives an LRU sweep, so the steer lands on the agent whose loop
    /// will read it rather than on a fresh one nobody drains.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_steer_in_the_turn_prologue_is_accepted_and_the_agent_stays_pinned() {
        const BOUND: std::time::Duration = std::time::Duration::from_secs(20);
        let state = crate::state::AppState::new().await.unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session = state
            .session_manager()
            .create_session(
                work_dir.path().to_path_buf(),
                "prologue steer".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let provider = Arc::new(RecordingProvider::default());
        let agent = state.get_agent(session.id.clone()).await.unwrap();
        agent
            .update_provider(provider.clone(), &session.id)
            .await
            .unwrap();
        let (release, loaded) = tokio::sync::oneshot::channel::<()>();
        state
            .set_extension_loading_task(
                session.id.clone(),
                tokio::spawn(async move {
                    let _ = loaded.await;
                    Vec::new()
                }),
            )
            .await;
        let mut rx = session_events::subscribe(&session.id);

        let _started = start_turn(
            state.clone(),
            TurnRequest::new(session.id.clone(), Message::user().with_text("begin")),
        )
        .await
        .unwrap();
        tokio::time::timeout(BOUND, async {
            while agent.loop_phase_snapshot().0
                != biorouter::agents::loop_phase::LoopPhase::Prologue
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the turn reaches its prologue");

        // D20: an LRU sweep while the turn runs.
        state.agent_manager.clear_sessions().await;
        let live = state
            .peek_agent(&session.id)
            .await
            .expect("the running turn's agent must stay resolvable");
        assert!(Arc::ptr_eq(&live, &agent), "and it must be the same agent");

        live.try_queue_soft_interrupt("use the 2024 cohort".into(), None)
            .expect("D12a: a turn in its prologue accepts a steer");
        release.send(()).unwrap();

        tokio::time::timeout(BOUND, async {
            loop {
                match rx.recv().await {
                    Ok(
                        SessionBusEvent::TurnFinished { .. } | SessionBusEvent::TurnError { .. },
                    ) => break,
                    Ok(_) => continue,
                    Err(_) => panic!("the bus closed before the turn ended"),
                }
            }
        })
        .await
        .expect("the turn finishes");
        let seen = provider.seen.lock().unwrap().clone();
        assert!(
            seen.first()
                .is_some_and(|call| call.iter().any(|text| text.contains("use the 2024 cohort"))),
            "the first model call must carry the prologue steer: {seen:?}"
        );
    }

    /// Item B, a later turn: `child` is a subagent of `parent` whose delegated
    /// run finished, and it takes a turn the daemon runs (the person typed into
    /// its tab). The turn is held in its prologue, on the session's extensions,
    /// while `parent` is stopped. Returns the stopped turn's result once it is
    /// recorded, and every bus event of the turn up to its terminal.
    async fn stop_a_later_subagent_turn_with_its_parent(
        state: &Arc<crate::state::AppState>,
        child: &str,
        parent: &str,
        cause: &biorouter::agents::subagent_handle::ChildStopCause,
    ) -> (biorouter::agents::SubagentResult, Vec<SessionBusEvent>) {
        use biorouter::agents::subagent_handle::{self as handles, BackgroundSubagent};
        const BOUND: std::time::Duration = std::time::Duration::from_secs(20);

        let handle =
            BackgroundSubagent::register(parent, child, "delegated work", CancellationToken::new());
        handles::begin_child_turn(child);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "delegated run",
        ));
        let agent = state.get_agent(child.to_string()).await.unwrap();
        let (release, loaded) = tokio::sync::oneshot::channel::<()>();
        state
            .set_extension_loading_task(
                child.to_string(),
                tokio::spawn(async move {
                    let _ = loaded.await;
                    Vec::new()
                }),
            )
            .await;
        let mut rx = session_events::subscribe(child);

        start_turn(
            state.clone(),
            TurnRequest::new(child.to_string(), Message::user().with_text("carry on")),
        )
        .await
        .unwrap();
        tokio::time::timeout(BOUND, async {
            while agent.loop_phase_snapshot().0
                != biorouter::agents::loop_phase::LoopPhase::Prologue
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the turn reaches its prologue");
        let stopped_generation = handle.child_turn_generation();

        // The parent's Stop, through this daemon's own turn registry.
        let services = crate::workspace::services::ServerWorkspaceServices::new(state.clone());
        let stopped = handles::stop_children_with(parent, None, cause, Some(&services));
        assert_eq!(
            stopped
                .iter()
                .map(|s| s.child_session_id.as_str())
                .collect::<Vec<_>>(),
            vec![child],
            "the parent's stop must stop the later turn"
        );
        assert!(
            !handle.is_cancelled(),
            "a later turn stops through the daemon, not the handle's token"
        );
        release.send(()).unwrap();

        let events = events_until_terminal(&mut rx, BOUND).await;
        let result = tokio::time::timeout(BOUND, async {
            loop {
                match handle.terminal_generation() {
                    Some(terminal) if terminal.generation == stopped_generation => {
                        break terminal.result
                    }
                    _ => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("the stopped turn must record its result");
        (result, events)
    }

    /// The rows of `session_id` that are the inline notice `text`.
    async fn stored_notices(
        state: &Arc<crate::state::AppState>,
        session_id: &str,
        text: &str,
    ) -> Vec<Message> {
        state
            .session_manager()
            .get_session(session_id, true)
            .await
            .unwrap()
            .conversation
            .unwrap_or_default()
            .messages()
            .iter()
            .filter(|message| stop_notice_text(message) == Some(text))
            .cloned()
            .collect()
    }

    /// Item B: a subagent stopped with the chat that started it records why,
    /// in a later turn as in its delegated run. The cause was recorded on the
    /// handle and read only by the delegated run's completion, so a later turn
    /// stopped by the parent's Stop ended "cancelled" with nothing saying who
    /// stopped it.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_later_subagent_turn_stopped_with_its_parent_says_why() {
        use biorouter::agents::subagent_handle::ChildStopCause;
        use biorouter::agents::subagent_result::SubagentStatus;

        let state = crate::state::AppState::new().await.unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let child = state
            .session_manager()
            .create_session(
                work_dir.path().to_path_buf(),
                "item b later turn stopped with its parent".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let agent = state.get_agent(child.id.clone()).await.unwrap();
        agent
            .update_provider(Arc::new(RecordingProvider::default()), &child.id)
            .await
            .unwrap();
        let cause = ChildStopCause::ParentMonitor {
            monitor: "budget".into(),
        };
        let sentence = cause.sentence();

        let (result, events) = stop_a_later_subagent_turn_with_its_parent(
            &state,
            &child.id,
            "item-b-later-turn-parent",
            &cause,
        )
        .await;

        assert!(
            matches!(
                events.last(),
                Some(SessionBusEvent::TurnFinished { reason, .. }) if reason == "cancelled"
            ),
            "the fixture must end through the reply stream, cancelled: {events:#?}"
        );
        assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
        assert!(
            result.summary.starts_with(&sentence),
            "the result must open with why: {result:?}"
        );
        let notices = stored_notices(&state, &child.id, &sentence).await;
        assert_eq!(notices.len(), 1, "one notice in the child's chat");
        assert!(!notices[0].is_agent_visible(), "the notice is user-only");
        let notice_at = events.iter().position(|event| {
            matches!(event, SessionBusEvent::Agent(AgentEvent::Message(m))
                if stop_notice_text(m) == Some(sentence.as_str()))
        });
        assert!(
            notice_at.is_some_and(|at| at + 1 < events.len()),
            "the notice is published before the turn's terminal: {events:#?}"
        );
    }

    /// The same when the stopped turn fails in its setup, after the stop: here
    /// a subagent row with no delegated runtime profile, which is refused once
    /// the extensions settle.
    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn a_later_subagent_turn_stopped_in_its_setup_says_why() {
        use biorouter::agents::subagent_handle::ChildStopCause;
        use biorouter::agents::subagent_result::SubagentStatus;

        let state = crate::state::AppState::new().await.unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let child = state
            .session_manager()
            .create_session(
                work_dir.path().to_path_buf(),
                "item b later turn stopped in setup".into(),
                SessionType::SubAgent,
            )
            .await
            .unwrap();
        let cause = ChildStopCause::ParentStopped;
        let sentence = cause.sentence();

        let (result, events) = stop_a_later_subagent_turn_with_its_parent(
            &state,
            &child.id,
            "item-b-setup-stop-parent",
            &cause,
        )
        .await;

        assert!(
            events
                .iter()
                .any(|event| matches!(event, SessionBusEvent::TurnError { .. })),
            "the fixture must fail in setup: {events:#?}"
        );
        assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
        assert!(
            result.summary.starts_with(&sentence),
            "the result must open with why: {result:?}"
        );
        let notices = stored_notices(&state, &child.id, &sentence).await;
        assert_eq!(notices.len(), 1, "one notice in the child's chat");
        assert!(!notices[0].is_agent_visible(), "the notice is user-only");
    }

    /// The text of a row that is only an inline system notice.
    fn stop_notice_text(message: &Message) -> Option<&str> {
        match message.content.as_slice() {
            [biorouter::conversation::message::MessageContent::SystemNotification(n)] => {
                Some(n.msg.as_str())
            }
            _ => None,
        }
    }

    fn is_terminal(ev: &SessionBusEvent) -> bool {
        matches!(
            ev,
            SessionBusEvent::TurnError { .. } | SessionBusEvent::TurnFinished { .. }
        )
    }

    /// Collect events up to and including the turn's terminal frame, giving up
    /// only at `deadline`.
    ///
    /// ⚠ This is NOT [`drain`], and the difference is why it exists. `drain`
    /// stops after a 200 ms *gap*, which answers "has the bus gone quiet?" —
    /// the right question for a test asserting that nothing more is coming.
    /// Ask it of an event that IS coming and the 200 ms silently becomes a race
    /// against the machine: a turn publishes its terminal only after
    /// `prepare_turn` has awaited the session's extension load and built an
    /// agent (config reads, session I/O), which on a loaded CI runner takes
    /// longer than the gap. The test then reports zero terminals and prints an
    /// empty vector, which reads as a lost event rather than a short wait.
    ///
    /// So wait on the *condition* — the terminal frame — with a deadline no
    /// healthy run comes near. A slow machine makes this slower, never red.
    async fn events_until_terminal(
        rx: &mut session_events::Subscription,
        deadline: std::time::Duration,
    ) -> Vec<SessionBusEvent> {
        let mut seen = Vec::new();
        let collect = async {
            while let Ok(ev) = rx.recv().await {
                let terminal = is_terminal(&ev);
                seen.push(ev);
                if terminal {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(deadline, collect).await;
        seen
    }

    /// The abort path end-to-end through the stream loop, which no test could
    /// reach before `drive_stream` was split out: `run_turn` needs a provider to
    /// get this far, and a provider-less session exits via
    /// `inference_start_failed` long before.
    ///
    /// Two properties, and the second is the one the implementation comment
    /// spends a paragraph on: an abort is republished CLASSIFIED, and is **not
    /// also forwarded raw**. `map_bus_event` renders both
    /// `SessionBusEvent::TurnError` and `AgentEvent::TurnAborted` as
    /// `MessageEvent::Error`, so forwarding both gives every consumer two
    /// terminal error frames for one abort.
    #[tokio::test]
    async fn an_abort_is_republished_classified_and_never_also_raw() {
        use biorouter::agents::TurnAbortCode;
        use biorouter::providers::errors::ProviderErrorKind;

        let sid = "br71-drive-stream-abort";
        let mut rx = session_events::subscribe(sid);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let stream = futures::stream::iter(vec![Ok(AgentEvent::TurnAborted {
            code: TurnAbortCode::ProviderFailure {
                kind: ProviderErrorKind::RateLimit,
            },
            message: "slow down".to_string(),
        })]);

        let terminal_error = drive_stream(
            sid,
            stream.boxed(),
            (
                &CancellationToken::new(),
                &crate::state::TurnStopRecord::detached(true),
            ),
            &mut all,
            None,
            &mut Vec::new(),
        )
        .await;
        assert!(terminal_error, "an abort ends the turn on an error");

        let seen = drain(&mut rx).await;
        assert!(
            !seen
                .iter()
                .any(|ev| matches!(ev, SessionBusEvent::Agent(AgentEvent::TurnAborted { .. }))),
            "the raw abort must not also reach the bus: {seen:?}"
        );
        let terminals: Vec<_> = seen
            .iter()
            .filter(|ev| {
                matches!(
                    ev,
                    SessionBusEvent::TurnError { .. } | SessionBusEvent::TurnFinished { .. }
                )
            })
            .collect();
        assert_eq!(terminals.len(), 1, "exactly one terminal: {seen:?}");
        let SessionBusEvent::TurnError {
            message,
            code,
            scope,
            retryable,
            provider_kind,
        } = terminals[0]
        else {
            panic!("expected a TurnError, got {:?}", terminals[0]);
        };
        assert_eq!(message, "slow down");
        assert_eq!(
            code,
            TurnAbortCode::ProviderFailure {
                kind: ProviderErrorKind::RateLimit
            }
            .wire_code()
        );
        // The full envelope, not a collapsed one: these three fields are what
        // the desktop's rate-limit recovery keys off.
        assert_eq!(scope, "provider");
        assert!(*retryable);
        assert_eq!(
            provider_kind.as_deref(),
            Some(ProviderErrorKind::RateLimit.wire_code())
        );
    }

    #[tokio::test]
    async fn provider_abort_keeps_private_details_off_diagnostics_but_on_bus() {
        use biorouter::agents::TurnAbortCode;
        use biorouter::providers::errors::ProviderErrorKind;
        use tracing::instrument::WithSubscriber;

        const SENTINEL: &str = "PRIVATE_PROVIDER_ABORT_2f58c9";
        let sid = "br71-private-provider-abort-log";
        let mut rx = session_events::subscribe(sid);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let stream = futures::stream::iter(vec![Ok(AgentEvent::TurnAborted {
            code: TurnAbortCode::ProviderFailure {
                kind: ProviderErrorKind::InvalidRequest,
            },
            message: format!("Bad request from private provider: {SENTINEL}"),
        })]);
        let capture = DiagnosticCapture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_target(true)
            .with_level(true)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();

        let terminal_error = drive_stream(
            sid,
            stream.boxed(),
            (
                &CancellationToken::new(),
                &crate::state::TurnStopRecord::detached(true),
            ),
            &mut all,
            None,
            &mut Vec::new(),
        )
        .with_subscriber(subscriber)
        .await;
        assert!(terminal_error, "a provider abort ends the turn on an error");

        let seen = drain(&mut rx).await;
        let terminal = seen
            .iter()
            .find(|event| matches!(event, SessionBusEvent::TurnError { .. }))
            .expect("the user-facing bus must retain the classified provider error");
        let SessionBusEvent::TurnError {
            message,
            code,
            scope,
            retryable,
            provider_kind,
        } = terminal
        else {
            unreachable!();
        };
        assert!(message.contains(SENTINEL));
        assert_eq!(code, "provider_failure");
        assert_eq!(scope, "provider");
        assert!(!retryable);
        assert_eq!(provider_kind.as_deref(), Some("invalid_request"));

        let diagnostics = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(diagnostics.contains("ERROR"));
        assert!(diagnostics.contains("workspace::turn"));
        assert!(diagnostics.lines().any(|line| {
            line.contains("Turn aborted")
                && line.contains("provider_failure")
                && line.contains("provider")
                && line.contains("invalid_request")
                && line.contains("retryable=false")
        }));
        assert!(
            !diagnostics.contains(SENTINEL),
            "private provider abort detail leaked into diagnostics: {diagnostics}"
        );
    }

    #[tokio::test]
    async fn drive_stream_preserves_message_before_persisted_ids_order() {
        use biorouter::agents::PersistedMessage;

        let sid = "br71-drive-stream-persist-order";
        let message_id = "br71-persisted-message";
        let mut rx = session_events::subscribe(sid);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let message = Message::assistant()
            .with_text("durable answer")
            .with_id(message_id);
        let stream = futures::stream::iter(vec![
            Ok(AgentEvent::Message(message)),
            Ok(AgentEvent::MessagesPersisted(vec![PersistedMessage {
                id: message_id.to_string(),
                user_visible: true,
            }])),
        ]);

        let terminal_error = drive_stream(
            sid,
            stream.boxed(),
            (
                &CancellationToken::new(),
                &crate::state::TurnStopRecord::detached(true),
            ),
            &mut all,
            None,
            &mut Vec::new(),
        )
        .await;
        assert!(!terminal_error);

        let seen = drain(&mut rx).await;
        assert_eq!(seen.len(), 2, "both producer events must reach the bus");
        let SessionBusEvent::Agent(AgentEvent::Message(message)) = &seen[0] else {
            panic!("message body must be published first: {seen:?}");
        };
        assert_eq!(message.id.as_deref(), Some(message_id));
        let SessionBusEvent::Agent(AgentEvent::MessagesPersisted(persisted)) = &seen[1] else {
            panic!("persisted-id accounting must follow the body: {seen:?}");
        };
        assert_eq!(persisted[0].id, message_id);
    }

    /// A turn that dies without publishing a terminal still gets one.
    ///
    /// `run_turn` publishes `TurnStarted` before any fallible work, and
    /// `tokio::spawn` swallows a panic into a `JoinHandle`. Drop that handle
    /// and a turn that panics anywhere afterwards — in the agent stream, in
    /// `track_tool_telemetry`, in a `Conversation` op — publishes a start and
    /// then nothing, forever: the module's "one terminal event per turn,
    /// always" becomes zero, and every observer (Task 7's watcher, Task 14's
    /// `wait:"final_message"`) blocks on a frame that will never come.
    ///
    /// `/reply` has had exactly this backstop since BR-33 ("Reply task
    /// terminated unexpectedly" → `internal_error`), but a *detached* turn has
    /// no handler to supervise it, so the runner has to carry its own.
    #[tokio::test]
    async fn a_turn_that_panics_still_publishes_a_terminal_event() {
        struct AcquireSuccessorOnDrop {
            state: Arc<crate::state::AppState>,
            session_id: String,
            acquired: Arc<std::sync::atomic::AtomicBool>,
        }

        impl Drop for AcquireSuccessorOnDrop {
            fn drop(&mut self) {
                if self
                    .state
                    .try_begin_turn_idempotent(&self.session_id, CancellationToken::new(), None)
                    .is_ok()
                {
                    self.acquired
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }

        let state = crate::state::AppState::new().await.unwrap();
        let sid = "br71-supervised-panic".to_string();
        let mut rx = session_events::subscribe(&sid);
        let guard = state
            .try_begin_turn_idempotent(&sid, CancellationToken::new(), None)
            .expect("session is idle");
        let successor_acquired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probe = AcquireSuccessorOnDrop {
            state: state.clone(),
            session_id: sid.clone(),
            acquired: successor_acquired.clone(),
        };

        let handle = tokio::spawn(supervise_turn(
            sid.clone(),
            guard,
            Arc::new(AtomicU8::new(TURN_OUTCOME_NONE)),
            async move {
                let _probe = probe;
                panic!("br71: deliberate panic, this backtrace is expected");
            },
        ));

        let ev = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("a panicking turn must still be bracketed")
            .unwrap();
        let SessionBusEvent::TurnError {
            code,
            scope,
            retryable,
            ..
        } = &ev
        else {
            panic!("expected a TurnError, got {ev:?}");
        };
        assert_eq!(code, "internal_error");
        assert_eq!(scope, TurnErrorScope::Internal.wire_value());
        assert!(retryable, "the client may retry a turn that fell over");
        handle.await.unwrap();
        assert!(
            !successor_acquired.load(std::sync::atomic::Ordering::SeqCst),
            "the session guard must survive the panicking body's unwind"
        );
        assert!(
            !state.is_turn_active(&sid),
            "the guard is released after the supervisor publishes the terminal"
        );
    }

    #[tokio::test]
    async fn panic_after_exact_child_outcome_preserves_result_and_finishes_cleanly() {
        let state = crate::state::AppState::new().await.unwrap();
        let sid = "br71-panic-after-child-outcome".to_string();
        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "br71-panic-after-child-outcome-parent",
            sid.clone(),
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&sid);
        let generation = handle.child_turn_generation();
        let mut rx = session_events::subscribe(&sid);
        let guard = state
            .try_begin_turn_idempotent(&sid, CancellationToken::new(), None)
            .expect("session is idle");
        let outcome = Arc::new(AtomicU8::new(TURN_OUTCOME_NONE));
        let turn_outcome = Arc::clone(&outcome);
        let turn_sid = sid.clone();

        supervise_turn(sid, guard, outcome, async move {
            let messages = Conversation::new_unvalidated([
                Message::user().with_text("finish the delegated work"),
                Message::assistant().with_text("PROVEN_CHILD_RESULT"),
            ]);
            record_child_turn_outcome(&turn_sid, false, false, &messages, 0, &turn_outcome);
            panic!("deliberate panic after exact child outcome");
        })
        .await;

        let terminal = handle
            .terminal_generation()
            .expect("the exact child result was lost");
        assert_eq!(terminal.generation, generation);
        assert_eq!(terminal.result.summary, "PROVEN_CHILD_RESULT");
        assert!(terminal.result.error.is_none());
        let seen = drain(&mut rx).await;
        assert_eq!(
            seen.len(),
            1,
            "the supervisor published a false error: {seen:?}"
        );
        assert!(matches!(
            &seen[0],
            SessionBusEvent::TurnFinished { reason, .. } if reason == "stop"
        ));
    }

    /// A turn that ends normally must NOT also get the supervisor's terminal —
    /// otherwise every turn would publish two.
    #[tokio::test]
    async fn a_turn_that_ends_cleanly_gets_no_extra_terminal() {
        let state = crate::state::AppState::new().await.unwrap();
        let sid = "br71-supervised-clean".to_string();
        let mut rx = session_events::subscribe(&sid);
        let guard = state
            .try_begin_turn_idempotent(&sid, CancellationToken::new(), None)
            .expect("session is idle");
        let publish_session_id = sid.clone();

        supervise_turn(
            sid,
            guard,
            Arc::new(AtomicU8::new(TURN_OUTCOME_NONE)),
            async move {
                session_events::publish(
                    &publish_session_id,
                    SessionBusEvent::TurnFinished {
                        reason: "stop".into(),
                        token_state: None,
                    },
                );
            },
        )
        .await;

        let seen = drain(&mut rx).await;
        assert_eq!(seen.len(), 1, "the supervisor must stay quiet: {seen:?}");
        assert!(matches!(seen[0], SessionBusEvent::TurnFinished { .. }));
    }

    #[tokio::test]
    async fn run_turn_refuses_a_guard_for_another_session_in_all_builds() {
        let state = crate::state::AppState::new().await.unwrap();
        let first_sid = "br71-guard-owner".to_string();
        let second_sid = "br71-guard-mismatch".to_string();
        let mut second_events = session_events::subscribe(&second_sid);
        let guard = state
            .try_begin_turn_idempotent(&first_sid, CancellationToken::new(), None)
            .expect("first session is idle");

        run_turn(
            state.clone(),
            TurnRequest::new(
                second_sid.clone(),
                Message::user().with_text("must not run"),
            ),
            guard,
            CancellationToken::new(),
        )
        .await;

        assert!(!state.is_turn_active(&first_sid));
        assert!(!state.is_turn_active(&second_sid));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), second_events.recv(),)
                .await
                .is_err(),
            "the unguarded session must not publish a turn lifecycle"
        );
    }

    #[tokio::test]
    async fn replies_into_subagent_sessions_are_stamped_user_direct() {
        // The pure stamping helper is what we assert; the full /reply path
        // exercises it via the session_type read it already performs.
        use biorouter::conversation::message::ProvenanceKind;
        let stamped =
            stamp_user_direct_if_subagent(Message::user().with_text("hi"), SessionType::SubAgent);
        assert_eq!(
            stamped.metadata.provenance.as_ref().unwrap().kind,
            ProvenanceKind::UserDirect
        );
        let untouched =
            stamp_user_direct_if_subagent(Message::user().with_text("hi"), SessionType::User);
        assert!(untouched.metadata.provenance.is_none());
    }

    /// `run_turn` is the ONE turn runner, so `workspace_send_prompt mode:"turn"`
    /// lands here as well — and its message is already stamped
    /// `AgentInjection` by the time it arrives. Relabelling it `UserDirect`
    /// because the target is a subagent would report `human_intervened: true`
    /// to the parent for a run no human touched.
    #[tokio::test]
    async fn an_agent_injection_into_a_subagent_keeps_its_own_provenance() {
        use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};
        let injected = Message::user()
            .with_text("from the parent")
            .with_provenance(MessageProvenance {
                kind: ProvenanceKind::AgentInjection,
                from_session_id: Some("s-parent".into()),
                from_session_name: Some("Planning chat".into()),
            });
        let stamped = stamp_user_direct_if_subagent(injected, SessionType::SubAgent);
        let provenance = stamped.metadata.provenance.as_ref().unwrap();
        assert_eq!(provenance.kind, ProvenanceKind::AgentInjection);
        assert_eq!(provenance.from_session_id.as_deref(), Some("s-parent"));
    }

    /// `start_turn` must hand back a subscription it opened itself, not leave
    /// the caller to race the turn it just spawned.
    ///
    /// `session_events::publish` is a pure LOOKUP and a no-op when the session
    /// has no ring — `subscribe` is the only thing that creates one. So the
    /// natural `let id = start_turn(..).await?; let rx = subscribe(&sid);`
    /// misses `TurnStarted`, and on a fast-failing turn (the provider-less path
    /// takes microseconds) misses the terminal as well; the caller then blocks
    /// forever on a `recv()` for events that were dropped on the floor. The
    /// daemon is `#[tokio::main]` multi-thread, so the spawned task genuinely
    /// can run before the caller's next statement.
    ///
    /// The real guard is the signature — a caller cannot express the race any
    /// more. This test is the end-to-end check that the subscription it returns
    /// really does carry the whole lifecycle, and it runs on a multi-thread
    /// runtime because a current-thread one cannot poll the spawned task until
    /// the test awaits and would hide the problem entirely.
    #[tokio::test(flavor = "multi_thread")]
    async fn start_turn_hands_back_a_subscription_that_cannot_have_missed_anything() {
        let state = crate::state::AppState::new().await.unwrap();
        let (_workdir, sid) = session(&state, "subscription-not-a-race").await;

        // Deliberately no `subscribe` of our own: the returned subscription is
        // the only way this test can see the bus.
        let mut started = start_turn(
            state.clone(),
            TurnRequest::new(sid.clone(), Message::user().with_text("go")),
        )
        .await
        .unwrap();
        assert!(started.turn_id.starts_with("turn-"));

        let first = tokio::time::timeout(std::time::Duration::from_secs(5), started.events.recv())
            .await
            .expect("TurnStarted must not have been published before we could listen")
            .unwrap();
        assert!(matches!(first, SessionBusEvent::TurnStarted { .. }));

        // And the terminal. ⚠ Wait for the frame itself, never for the bus to
        // fall quiet for 200 ms: this path is only "microseconds" on an idle
        // machine, and `prepare_turn` awaits the session's extension load and
        // builds an agent before it can fail. Under CI contention that
        // outran a `drain`, which then reported zero terminals and an empty
        // vector — indistinguishable from the lost-event bug this test exists
        // to catch.
        let mut lifecycle =
            events_until_terminal(&mut started.events, std::time::Duration::from_secs(30)).await;
        // Only now is silence meaningful: a second terminal would be an extra
        // publish, and by here the first has already arrived.
        lifecycle.extend(drain(&mut started.events).await);

        let terminals: Vec<_> = lifecycle.into_iter().filter(is_terminal).collect();
        assert_eq!(terminals.len(), 1, "exactly one terminal: {terminals:?}");
    }

    /// Cancelling a turn must end it even when the agent is not yielding.
    ///
    /// `/reply`'s loop is a `select!` whose first arm is
    /// `_ = task_cancel.cancelled() => break`, so tripping the token ends the
    /// turn within one iteration *regardless of what the agent is doing*. A
    /// bare `while let Some(item) = stream.next().await` can only end when the
    /// agent yields, and `AppState::cancel_turn` deliberately does NOT remove
    /// the map entry — it relies on the `TurnGuard` clearing the slot as the
    /// turn task unwinds. So an agent parked inside a provider call that never
    /// observes the token would hold the session's turn lock forever and every
    /// later `/reply` would 409 until the daemon restarted. This codebase has
    /// already shipped that failure once (the Versa/Bedrock no-timeout freeze).
    /// It also neuters `ActiveWorkKind::DetachedTurn`'s cancel closure, whose
    /// only effect is to trip this same token.
    ///
    /// `stream::pending()` is the agent that never yields.
    #[tokio::test]
    async fn a_cancelled_turn_escapes_a_stream_that_never_yields() {
        let sid = "br71-drive-stream-cancel";
        let mut rx = session_events::subscribe(sid);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        // An agent that never yields, and a Stop that lands once the runner is
        // parked on it — tripped by that very poll rather than by a timer.
        let stream = futures::stream::poll_fn(
            move |_| -> std::task::Poll<Option<anyhow::Result<AgentEvent>>> {
                trip.cancel();
                std::task::Poll::Pending
            },
        );

        let terminal_error = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            drive_stream(
                sid,
                stream.boxed(),
                (&cancel, &crate::state::TurnStopRecord::detached(true)),
                &mut all,
                None,
                &mut Vec::new(),
            ),
        )
        .await
        .expect("a cancelled turn must escape a stalled agent stream");

        // Cancellation is not an error terminal: `/reply` breaks with
        // `terminal_error` still false and finishes with `reason: "cancelled"`,
        // and `run_turn` reads the token for the same decision.
        assert!(!terminal_error, "cancellation is not a terminal error");
        let seen = drain(&mut rx).await;
        assert!(
            seen.is_empty(),
            "the loop publishes nothing of its own on cancel: {seen:?}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn cancellation_settles_an_accepted_interrupt_before_dropping_the_stream() {
        use biorouter::agents::{Agent, AgentConfig, InterruptRefused, TurnId};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};
        use biorouter::session::SessionManager;

        let data_dir = tempfile::TempDir::new().unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
        let session = session_manager
            .create_session(
                work_dir.path().to_path_buf(),
                "cancelled accepted interrupt".into(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            Arc::clone(&session_manager),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        agent.open_for_turn(TurnId::new("turn-cancel-settlement"));
        let provenance = MessageProvenance {
            kind: ProvenanceKind::UserDirect,
            from_session_id: Some("parent-session".into()),
            from_session_name: Some("Parent".into()),
        };
        agent
            .try_queue_soft_interrupt("please preserve this".into(), Some(provenance.clone()))
            .expect("the running turn must accept the interrupt");

        let mut rx = session_events::subscribe(&session.id);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let stream = futures::stream::pending::<anyhow::Result<AgentEvent>>();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut stop_record = Vec::new();
        let terminal_error = drive_stream(
            &session.id,
            stream.boxed(),
            (&cancel, &crate::state::TurnStopRecord::detached(true)),
            &mut all,
            Some(&agent),
            &mut stop_record,
        )
        .await;

        assert!(!terminal_error);
        assert_eq!(all.len(), 1);
        assert_eq!(all.messages()[0].as_concat_text(), "please preserve this");
        assert_eq!(
            all.messages()[0].metadata.provenance,
            Some(provenance.clone())
        );
        // Item 7: the accepted steer, then the stop notice the turn now ends on.
        let seen = drain(&mut rx).await;
        assert!(
            matches!(
                seen.as_slice(),
                [
                    SessionBusEvent::Agent(AgentEvent::Message(message)),
                    SessionBusEvent::Agent(AgentEvent::Message(notice)),
                ] if message.as_concat_text() == "please preserve this"
                    && message.metadata.provenance == Some(provenance.clone())
                    && biorouter::agents::stopped_turn::is_turn_stopped_note(notice)
            ),
            "unexpected bus events: {seen:#?}"
        );

        let stored = session_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        assert_eq!(stored.messages().len(), 2);
        assert_eq!(stored.messages()[0].metadata.provenance, Some(provenance));
        assert_eq!(
            stop_record.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            stored
                .messages()
                .iter()
                .map(|m| m.id.clone())
                .collect::<Vec<_>>(),
            "the stop record names every row the Stop wrote, in stored order"
        );
        assert!(agent
            .settle_carried_over_soft_interrupts(&session.id)
            .await
            .unwrap()
            .is_empty());
        assert!(matches!(
            agent.try_queue_soft_interrupt("too late".into(), None),
            Err(InterruptRefused::TurnEnded)
        ));
    }

    /// Item 7 — a Stop that worked left NOTHING durable behind.
    ///
    /// Measured on `biorouter serve` and on the desktop app (2026-09-13): the
    /// streamed half-reply and the "Stopped." line were both on screen, but the
    /// store held only the user's prompt, so a reload, a second window and
    /// History all showed a chat ending on the user's message with no reply and
    /// no word that one had been interrupted. Two separate losses:
    ///
    /// * the reply loop persists an iteration's rows only at its END, and this
    ///   runner drops the stream the moment the token trips, so the prefix the
    ///   user READ was never written; and
    /// * "Stopped." was a renderer-only flag on a 5 s timer.
    ///
    /// The stream below is a reply that was mid-sentence: a signed thinking
    /// block, two text chunks under one id, a live-only retry narration, and a
    /// row an EARLIER iteration had already persisted but whose
    /// `MessagesPersisted` the runner never got to see. Then it parks, the way
    /// a provider call does, until the Stop.
    #[tokio::test]
    #[serial]
    async fn a_stopped_turn_keeps_the_text_it_streamed_and_says_it_was_stopped() {
        use biorouter::agents::{Agent, AgentConfig};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::conversation::message::{MessageContent, SystemNotificationType};
        use biorouter::session::SessionManager;

        let data_dir = tempfile::TempDir::new().unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
        let session = session_manager
            .create_session(
                work_dir.path().to_path_buf(),
                "stopped mid-reply".into(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let prompt = Message::user()
            .with_id("stop-prompt")
            .with_text("Write about the telescope.");
        session_manager
            .add_message(&session.id, &prompt)
            .await
            .unwrap();
        let earlier = Message::assistant()
            .with_id("stop-earlier-iteration")
            .with_text("An earlier iteration's answer.");
        session_manager
            .add_message(&session.id, &earlier)
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            Arc::clone(&session_manager),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));

        let events = vec![
            Ok(AgentEvent::Message(earlier.clone())),
            Ok(AgentEvent::Message(
                Message::assistant()
                    .with_id("stop-reply")
                    .with_thinking("planning the essay", "sig-1"),
            )),
            Ok(AgentEvent::Message(
                Message::assistant()
                    .with_id("stop-reply")
                    .with_text("The telescope "),
            )),
            Ok(AgentEvent::Message(
                Message::assistant()
                    .with_id("stop-reply")
                    .with_text("was invented in"),
            )),
            Ok(AgentEvent::Message(
                Message::assistant().with_system_notification(
                    SystemNotificationType::InlineMessage,
                    "Model call failed: blip. Retrying (1/3)…",
                ),
            )),
        ];
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        // D21: the Stop lands the moment the runner asks for the item after the
        // last one — a handshake on the stream itself, not a 150 ms bet that the
        // five events were drained first.
        let stream = futures::stream::iter(events).chain(futures::stream::poll_fn(
            move |_| -> std::task::Poll<Option<anyhow::Result<AgentEvent>>> {
                trip.cancel();
                std::task::Poll::Pending
            },
        ));

        let mut rx = session_events::subscribe(&session.id);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let mut stop_record = Vec::new();
        let terminal_error = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            drive_stream(
                &session.id,
                stream.boxed(),
                (&cancel, &crate::state::TurnStopRecord::detached(true)),
                &mut all,
                Some(&agent),
                &mut stop_record,
            ),
        )
        .await
        .expect("a stopped turn must still escape its parked stream");
        assert!(!terminal_error, "a Stop is not an error terminal");

        let stored = session_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let stored = stored.messages();
        let ids: Vec<Option<&str>> = stored.iter().map(|m| m.id.as_deref()).collect();
        assert_eq!(
            stored.len(),
            4,
            "prompt, earlier iteration, the stopped reply, the cancel note: got {ids:?}"
        );
        assert_eq!(stored[0].id.as_deref(), Some("stop-prompt"));
        assert_eq!(
            stored[1].id.as_deref(),
            Some("stop-earlier-iteration"),
            "a row the store already holds is never written twice"
        );

        let reply = &stored[2];
        assert_eq!(reply.id.as_deref(), Some("stop-reply"));
        assert_eq!(reply.as_concat_text(), "The telescope was invented in");
        assert!(
            reply
                .content
                .iter()
                .all(|c| matches!(c, MessageContent::Text(_))),
            "only the prose is kept: an unfinished signed thinking block cannot be \
             replayed to a provider — {:?}",
            reply.content
        );
        assert!(reply.is_agent_visible() && reply.is_user_visible());

        let notice = &stored[3];
        assert!(
            biorouter::agents::stopped_turn::is_turn_stopped_note(notice),
            "the turn the person stopped must end on the cancel note: {:?}",
            notice.content
        );
        assert!(
            notice.is_user_visible() && notice.is_agent_visible(),
            "the note is a record for the person and the model both (owner ruling 2026-11-17)"
        );

        // A second window following the chat learns it too. The half-reply is
        // NOT re-published: every observer already holds it, chunk by chunk, and
        // a second full copy under the same id would be concatenated onto it.
        let seen = drain(&mut rx).await;
        let published: Vec<&Message> = seen
            .iter()
            .filter_map(|event| match event {
                SessionBusEvent::Agent(AgentEvent::Message(message)) => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(
            published.len(),
            6,
            "the five streamed frames, then the notice: {seen:#?}"
        );
        assert_eq!(
            published[5].id, notice.id,
            "the stop notice is published last"
        );
        assert_eq!(
            published
                .iter()
                .filter(|m| m.id.as_deref() == Some("stop-reply"))
                .count(),
            3,
            "the kept reply is not re-published on top of its own chunks"
        );
        assert!(
            !all.messages().iter().any(|m| m.id == notice.id),
            "the notice is not the turn's output: a subagent's result is read from this"
        );

        // …and the window that pressed Stop is handed exactly what it wrote, so
        // it can show what a reload will show.
        assert_eq!(
            stop_record,
            stored[2..].to_vec(),
            "the stop record is the rows the Stop wrote, as stored"
        );
    }

    /// A turn something other than the person cancelled (another agent's
    /// `workspace_close`, the chat that started a subagent, the orphan reaper)
    /// ends on the short line for people only: the cancel note would tell the
    /// model the person did something nobody did.
    #[tokio::test]
    #[serial]
    async fn a_turn_cancelled_by_something_else_ends_on_the_short_line() {
        use biorouter::agents::stopped_turn::{is_turn_stopped_note, TURN_ENDED_NOTICE};
        use biorouter::agents::{Agent, AgentConfig};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::session::SessionManager;

        let data_dir = tempfile::TempDir::new().unwrap();
        let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
        let session = session_manager
            .create_session(
                std::env::temp_dir(),
                "cancelled by another agent".into(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            Arc::clone(&session_manager),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        let stream = futures::stream::pending::<anyhow::Result<AgentEvent>>();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut all = Conversation::new_unvalidated(Vec::new());
        let mut stop_record = Vec::new();
        let terminal_error = drive_stream(
            &session.id,
            stream.boxed(),
            (&cancel, &crate::state::TurnStopRecord::detached(false)),
            &mut all,
            Some(&agent),
            &mut stop_record,
        )
        .await;

        assert!(!terminal_error);
        let stored = session_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        assert!(
            !stored.messages().iter().any(is_turn_stopped_note),
            "no cancel note for a cancel the person did not make: {stored:?}"
        );
        let [notice] = stored.messages().as_slice() else {
            panic!("one row, the short line: {stored:?}");
        };
        assert_eq!(stop_notice_text(notice), Some(TURN_ENDED_NOTICE));
        assert!(notice.is_user_visible() && !notice.is_agent_visible());
        assert_eq!(stop_record.len(), 1);
    }

    /// A turn that ended on its own was not stopped, and must not say it was —
    /// nor keep a second copy of a reply its own tail already wrote.
    #[tokio::test]
    #[serial]
    async fn a_turn_that_finishes_on_its_own_records_no_stop() {
        use biorouter::agents::{Agent, AgentConfig};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::session::SessionManager;

        let data_dir = tempfile::TempDir::new().unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
        let session = session_manager
            .create_session(
                work_dir.path().to_path_buf(),
                "finished on its own".into(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            Arc::clone(&session_manager),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        let stream = futures::stream::iter(vec![Ok(AgentEvent::Message(
            Message::assistant()
                .with_id("whole")
                .with_text("A whole answer."),
        ))]);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let mut stop_record = Vec::new();
        let cancel = CancellationToken::new();
        let terminal_error = drive_stream(
            &session.id,
            stream.boxed(),
            (&cancel, &crate::state::TurnStopRecord::detached(true)),
            &mut all,
            Some(&agent),
            &mut stop_record,
        )
        .await;
        assert!(!terminal_error);
        // A Stop that arrives after the stream is over is the idempotent no-op.
        cancel.cancel();

        assert!(
            stop_record.is_empty(),
            "no stop was recorded: {stop_record:?}"
        );
        let stored = session_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap_or_default();
        assert!(
            stored.messages().is_empty(),
            "the runner writes nothing for a turn that was not stopped: {:?}",
            stored.messages()
        );
    }

    #[tokio::test]
    #[serial]
    async fn a_stream_error_settles_an_accepted_interrupt_before_the_error_terminal() {
        use biorouter::agents::{Agent, AgentConfig, InterruptRefused, TurnId};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};
        use biorouter::session::SessionManager;

        let data_dir = tempfile::TempDir::new().unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
        let session = session_manager
            .create_session(
                work_dir.path().to_path_buf(),
                "errored accepted interrupt".into(),
                SessionType::Hidden,
            )
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            Arc::clone(&session_manager),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        let delegated = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            &session.id,
            "stream-error-child",
            "stream error child",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn("stream-error-child");
        delegated.complete(biorouter::agents::SubagentResult::from_error(
            "terminal under stream-error supervision",
        ));
        agent.open_for_turn(TurnId::new("turn-error-settlement"));
        let provenance = MessageProvenance {
            kind: ProvenanceKind::UserDirect,
            from_session_id: Some("parent-session".into()),
            from_session_name: Some("Parent".into()),
        };
        agent
            .try_queue_soft_interrupt("preserve before error".into(), Some(provenance.clone()))
            .expect("the running turn must accept the interrupt");

        let mut rx = session_events::subscribe(&session.id);
        let mut all = Conversation::new_unvalidated(Vec::new());
        // D19: the reply had streamed prose (two chunks of one id) when the
        // stream failed. It used to be dropped here — only a Stop kept it — so
        // the store held a steer without the half-answer it reacted to.
        let chunk = |text: &str| {
            Ok(AgentEvent::Message(
                Message::assistant()
                    .with_id("streamed-reply")
                    .with_text(text),
            ))
        };
        let stream = futures::stream::iter(vec![
            chunk("Half of the answer"),
            chunk(", and a little more"),
            Err(anyhow::anyhow!("provider hung up")),
        ]);
        let terminal_error = drive_stream(
            &session.id,
            stream.boxed(),
            (
                &CancellationToken::new(),
                &crate::state::TurnStopRecord::detached(true),
            ),
            &mut all,
            Some(&agent),
            &mut Vec::new(),
        )
        .await;

        assert!(terminal_error);
        assert_eq!(all.len(), 3);
        assert_eq!(all.messages()[1].as_concat_text(), "preserve before error");
        assert_eq!(all.messages()[1].metadata.provenance, Some(provenance));
        assert_eq!(
            all.messages()[1].metadata.steer_outcome,
            Some(biorouter::conversation::message::SteerOutcome::Unanswered),
            "D4: the model never read this steer"
        );
        assert!(all.messages()[2]
            .as_concat_text()
            .contains("terminal under stream-error supervision"));
        let seen = drain(&mut rx).await;
        assert!(
            matches!(
                seen.as_slice(),
                [
                    SessionBusEvent::Agent(AgentEvent::Message(_)),
                    SessionBusEvent::Agent(AgentEvent::Message(_)),
                    SessionBusEvent::Agent(AgentEvent::Message(interrupt)),
                    SessionBusEvent::Agent(AgentEvent::Message(delegated_result)),
                    SessionBusEvent::TurnError { code, .. }
                ] if interrupt.as_concat_text() == "preserve before error"
                    && delegated_result.as_concat_text().contains("terminal under stream-error supervision")
                    && code == "inference_error"
            ),
            "unexpected bus events: {seen:#?}"
        );
        let stored = session_manager
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let stored_texts: Vec<String> = stored
            .messages()
            .iter()
            .map(|message| message.as_concat_text())
            .collect();
        assert_eq!(stored_texts.len(), 3, "{stored_texts:?}");
        assert_eq!(
            stored_texts[0], "Half of the answer, and a little more",
            "D19: the streamed prose is kept, BEFORE the steer that reacted to it"
        );
        assert_eq!(stored_texts[1], "preserve before error");
        assert!(delegated.latest_generation_collected());
        assert!(matches!(
            agent.try_queue_soft_interrupt("too late".into(), None),
            Err(InterruptRefused::TurnEnded)
        ));
    }

    #[tokio::test]
    async fn cancellation_releases_a_suspended_write_before_settling_steers() {
        use biorouter::agents::{Agent, AgentConfig};
        use biorouter::config::permission::PermissionManager;
        use biorouter::config::BioRouterMode;
        use biorouter::session::SessionManager;

        let data = tempfile::TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new(data.path().to_path_buf()));
        let session = sessions
            .create_session(
                data.path().to_path_buf(),
                "cancel write".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let agent = Agent::with_config(AgentConfig::new(
            sessions.clone(),
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        agent.prepare_soft_interrupt_turn();
        agent
            .try_queue_soft_interrupt("keep my correction".into(), None)
            .unwrap();
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(data.path().join("sessions/sessions.db")),
            )
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let id = session.id.clone();
        let stream = futures::stream::once(async {
            let mut tx = pool.begin().await.unwrap();
            sqlx::query("UPDATE sessions SET name = name WHERE id = ?")
                .bind(&id)
                .execute(&mut *tx)
                .await
                .unwrap();
            // Cancellation is raised only after SQLite holds the write lock.
            // Keeping this transaction in the suspended stream reproduces a
            // stopped steer write without sleeps or a production test hook.
            signal.cancel();
            std::future::pending::<()>().await;
            drop(tx);
            Ok(AgentEvent::Message(
                Message::assistant().with_text("unreachable"),
            ))
        })
        .boxed();
        let mut all = Conversation::new_unvalidated(Vec::new());
        let mut stopped = Vec::new();
        let failed = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            drive_stream(
                &session.id,
                stream,
                (&cancel, &crate::state::TurnStopRecord::detached(true)),
                &mut all,
                Some(&agent),
                &mut stopped,
            ),
        )
        .await
        .expect(
            "settlement must release the stream's writer, not wait for SQLite's 5s busy timeout",
        );
        assert!(!failed);
        let stored = sessions
            .get_session(&session.id, true)
            .await
            .unwrap()
            .conversation
            .unwrap();
        let steers: Vec<_> = stored
            .messages()
            .iter()
            .filter(|message| message.as_concat_text() == "keep my correction")
            .collect();
        assert_eq!(steers.len(), 1);
        assert_eq!(
            steers[0].metadata.steer_outcome,
            Some(biorouter::conversation::message::SteerOutcome::Unanswered)
        );
        assert_eq!(
            stored
                .messages()
                .iter()
                .filter(|message| biorouter::agents::stopped_turn::is_turn_stopped_note(message))
                .count(),
            1,
            "one cancel note for one Stop"
        );
        assert!(!agent.has_soft_interrupts());
    }

    /// A mid-stream inference failure keeps `/reply`'s wire code.
    ///
    /// `"stream_error"` is not a free string: the desktop mints it itself for a
    /// dead SSE socket (`chatStreamStore.tsx`, `clientTurnError(error,
    /// 'stream_error', 'transport')`) and reserves it in `ChatTurnError`'s
    /// `MIDSTREAM_CODES`. Publishing it here for a *model* failure would make
    /// one code name two unrelated things — a provider/inference failure and a
    /// dropped connection — separable only by `scope`, and would silently
    /// re-bucket every log and dashboard keyed on `code` the moment Task 8
    /// moves `/reply` onto this runner. The handler's own arm for the identical
    /// `Ok(Some(Err(e)))` case publishes `"inference_error"`; so does this one.
    #[tokio::test]
    async fn a_mid_stream_failure_keeps_the_handlers_inference_error_code() {
        let sid = "br71-drive-stream-error";
        let mut rx = session_events::subscribe(sid);
        let mut all = Conversation::new_unvalidated(Vec::new());
        let stream = futures::stream::iter(vec![Err(anyhow::anyhow!("provider hung up"))]);

        let terminal_error = drive_stream(
            sid,
            stream.boxed(),
            (
                &CancellationToken::new(),
                &crate::state::TurnStopRecord::detached(true),
            ),
            &mut all,
            None,
            &mut Vec::new(),
        )
        .await;
        assert!(terminal_error, "a stream error ends the turn on an error");

        let seen = drain(&mut rx).await;
        assert_eq!(seen.len(), 1, "exactly one frame: {seen:?}");
        let SessionBusEvent::TurnError { code, scope, .. } = &seen[0] else {
            panic!("expected a TurnError, got {:?}", seen[0]);
        };
        assert_eq!(
            code, "inference_error",
            "`stream_error` is the desktop's own code for a dead SSE socket"
        );
        assert_eq!(scope, "inference");
    }

    /// A defaulted `TurnExtras` must not put an EMPTY string in the
    /// `session_type` telemetry dimension.
    ///
    /// The label is written verbatim into `session_type` on three counters
    /// (`session_completions`, `session_duration_ms`, `session_tokens`). Task 8
    /// builds `TurnExtras` by struct literal for `/reply`, so a field that
    /// defaults to nothing means one forgotten line makes
    /// `session_completions{session_type=""}` appear while the existing
    /// `session_type="app"` series silently loses the volume — defeating the
    /// only reason this derived copy of the metrics block exists. A type with
    /// no meaningless value cannot express that, and the default is the
    /// interactive turn `/reply` reports today.
    #[test]
    fn the_default_turn_kind_is_the_one_reply_already_reports() {
        assert_eq!(TurnKind::default(), TurnKind::Interactive);
        assert_eq!(TurnExtras::default().kind.session_type(), "app");
        assert_eq!(TurnKind::Workspace.session_type(), "workspace");
        // …and the workspace constructor still labels itself.
        let request = TurnRequest::new("s".to_string(), Message::user().with_text("x"));
        assert_eq!(request.extras.kind, TurnKind::Workspace);
    }

    /// Reconciliation #9: the terminal-error CLASSIFIER moved out of `/reply`
    /// with its fidelity intact. This is the test that stops the refactor from
    /// silently collapsing every abort to `(Inference, false, None)` — which
    /// would delete the desktop's rate-limit/retry/compaction recovery, because
    /// `scope:"provider"`, `retryable:true` and `provider_kind` are exactly what
    /// it keys off and nothing else in the process emits them.
    #[test]
    fn abort_codes_classify_exactly_as_the_pre_refactor_handler_did() {
        use biorouter::agents::TurnAbortCode;
        use biorouter::providers::errors::ProviderErrorKind;

        // A transient provider failure: scope provider, retryable, kind named.
        let (scope, retryable, kind) = classify_abort(&TurnAbortCode::ProviderFailure {
            kind: ProviderErrorKind::RateLimit,
        });
        assert_eq!(scope, TurnErrorScope::Provider);
        assert!(
            retryable,
            "a rate limit is transient: the client retries it"
        );
        assert_eq!(
            kind.as_deref(),
            Some(ProviderErrorKind::RateLimit.wire_code())
        );

        // A non-transient one: still provider-scoped, still named, not retryable.
        let (scope, retryable, kind) = classify_abort(&TurnAbortCode::ProviderFailure {
            kind: ProviderErrorKind::Auth,
        });
        assert_eq!(scope, TurnErrorScope::Provider);
        assert!(!retryable, "a bad credential never succeeds on retry");
        assert_eq!(kind.as_deref(), Some("auth"));

        // #31/#41: a local store failure is NOT the provider's fault.
        assert_eq!(
            classify_abort(&TurnAbortCode::SessionStore),
            (TurnErrorScope::Session, false, None)
        );
        assert_eq!(
            classify_abort(&TurnAbortCode::ToolLoop {
                tool: "shell".into()
            }),
            (TurnErrorScope::Inference, false, None)
        );
        assert_eq!(
            classify_abort(&TurnAbortCode::WorkerTimeout {
                agent: "reviewer".into(),
                elapsed_s: 90,
            }),
            (TurnErrorScope::Inference, true, None)
        );
    }

    /// The two signed aborts must not classify alike. A dropped connection
    /// mid-tool-call is transient and the agent rolled the turn back, so the
    /// client gets a Retry; signed history that cannot be replayed unchanged has
    /// nowhere to resume from and must not.
    #[test]
    fn only_the_rolled_back_signed_abort_is_retryable() {
        use biorouter::agents::TurnAbortCode;

        assert_eq!(
            classify_abort(&TurnAbortCode::SignedStreamTruncated),
            (TurnErrorScope::Inference, true, None)
        );
        assert_eq!(
            classify_abort(&TurnAbortCode::SignedReplayInvalidated),
            (TurnErrorScope::Inference, false, None)
        );
    }

    /// **`workspace_send_prompt mode:"turn"` reflects in an open tab live.**
    ///
    /// The injected prompt is persisted by `Agent::reply` like any other user
    /// message, and `Agent::reply` deliberately does NOT yield a `Message` frame
    /// for a user prompt — #66's rule, on the premise that "the client authored
    /// it and already holds it". That premise is false for an injection: the
    /// target's tab authored nothing, so with no frame carrying the body the
    /// message appears only after a reload. `Agent::reply` therefore publishes
    /// an agent-injected row straight onto the session bus, at the point it
    /// becomes durable.
    ///
    /// Driven through the real `run_turn` against a provider that RESTORES but
    /// cannot infer (`ollama`, naming a model that is not there). Getting past
    /// provider restore is what matters: a name the factory does not know fails
    /// in setup, before `Agent::reply` runs at all, so the prompt is never
    /// persisted and the test would pass for the wrong reason. Failing at
    /// inference instead is the point — the publish must already have happened,
    /// because that is where the row became durable.
    #[tokio::test]
    async fn an_injected_turns_prompt_reaches_the_targets_open_tab_live() {
        use biorouter::conversation::message::{MessageProvenance, ProvenanceKind};

        const INJECTED: &str = "br71-injected-turn-live-marker";

        let state = crate::state::AppState::new().await.unwrap();
        let workdir = tempfile::TempDir::new().unwrap();
        let target = state
            .session_manager()
            .create_session(
                workdir.path().to_path_buf(),
                "br71 injected turn live".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        state
            .session_manager()
            .update(&target.id)
            .provider_name("ollama")
            .model_config(biorouter::model::ModelConfig::new("br71-turn-model").unwrap())
            .apply()
            .await
            .unwrap();

        // An observer, subscribed BEFORE the turn — the bus is a broadcast with
        // no replay, so a subscription opened afterwards proves nothing.
        let mut observer = biorouter::session_events::subscribe(&target.id);

        let cancel = CancellationToken::new();
        let guard = state
            .try_begin_turn_idempotent(&target.id, cancel.clone(), None)
            .expect("the target is idle");
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            run_turn(
                state,
                TurnRequest::new(
                    target.id.clone(),
                    Message::user()
                        .with_text(INJECTED)
                        .with_provenance(MessageProvenance {
                            kind: ProvenanceKind::AgentInjection,
                            from_session_id: Some("br71-injecting-caller".into()),
                            from_session_name: Some("the other chat".into()),
                        }),
                ),
                guard,
                cancel,
            ),
        )
        .await;

        let mut saw_body = false;
        while let Ok(event) = observer.try_recv() {
            if let SessionBusEvent::Agent(biorouter::agents::AgentEvent::Message(m)) = event {
                if !message_text_contains(&m, INJECTED) {
                    continue;
                }
                // The DURABLE row, not a pre-write copy: `add_message_adopting_uid`
                // stamps the minted uid, and a frame with `id: None` is one the
                // renderer cannot reconcile against the stored twin that arrives
                // with the next snapshot.
                assert!(
                    m.id.is_some(),
                    "the injected prompt was published before it was durable"
                );
                saw_body = true;
            }
        }
        assert!(
            saw_body,
            "no Message frame carried the injected prompt, so an open tab would \
             show it only after a reload"
        );
    }

    /// The control for the test above, and the thing that keeps it from being
    /// vacuous: an ORDINARY user prompt still gets no `Message` frame. #66's
    /// ordering rule depends on that — the client's own prompt is named by
    /// `MessagesPersisted` and never yielded — so a publish that fired for every
    /// user message would be a regression wearing the same green tick.
    #[tokio::test]
    async fn an_ordinary_user_prompt_is_still_never_published_as_a_message() {
        const TYPED: &str = "br71-ordinary-prompt-marker";

        let state = crate::state::AppState::new().await.unwrap();
        let workdir = tempfile::TempDir::new().unwrap();
        let target = state
            .session_manager()
            .create_session(
                workdir.path().to_path_buf(),
                "br71 ordinary prompt".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        state
            .session_manager()
            .update(&target.id)
            .provider_name("ollama")
            .model_config(biorouter::model::ModelConfig::new("br71-turn-model").unwrap())
            .apply()
            .await
            .unwrap();

        let mut observer = biorouter::session_events::subscribe(&target.id);

        let cancel = CancellationToken::new();
        let guard = state
            .try_begin_turn_idempotent(&target.id, cancel.clone(), None)
            .expect("the target is idle");
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            run_turn(
                state,
                TurnRequest::new(target.id.clone(), Message::user().with_text(TYPED)),
                guard,
                cancel,
            ),
        )
        .await;

        while let Ok(event) = observer.try_recv() {
            if let SessionBusEvent::Agent(biorouter::agents::AgentEvent::Message(m)) = event {
                assert!(
                    !message_text_contains(&m, TYPED),
                    "an ordinary typed prompt was published as a Message frame; \
                     #66's ordering rule assumes it never is"
                );
            }
        }
    }

    // ─── Item A: a later child turn reports a monitor's stop ───

    fn local_checker() -> biorouter::decision::model::DecisionModelEntry {
        biorouter::decision::model::DecisionModelEntry {
            provider: "test_decision".into(),
            model: "local-checker".into(),
            display_name: "local-checker".into(),
            context_tokens: 4_096,
            kinds: vec![biorouter::decision::types::DecisionKindTag::Binary],
            tier: biorouter::privacy::ProviderTier::Private,
            affiliation: Some(biorouter::privacy::affiliation::ModelAffiliation::Local),
            adapter: biorouter::decision::DecisionAdapter::SystemOne,
            local: true,
            load_refusal: None,
        }
    }

    /// A decision model on this computer that answers P(yes) = 0.9 to every
    /// question, so a monitor at 0.5 fires.
    struct YesChecker;

    #[async_trait::async_trait]
    impl biorouter::decision::model::DecisionModel for YesChecker {
        fn model_ref(&self) -> biorouter::decision::DecisionModelRef {
            local_checker().model_ref()
        }
        fn display_name(&self) -> String {
            "local-checker".into()
        }
        fn tier(&self) -> biorouter::privacy::ProviderTier {
            biorouter::privacy::ProviderTier::Private
        }
        fn affiliation(&self) -> Option<biorouter::privacy::affiliation::ModelAffiliation> {
            Some(biorouter::privacy::affiliation::ModelAffiliation::Local)
        }
        fn caps(&self) -> biorouter::decision::model::DecisionCaps {
            biorouter::decision::model::DecisionCaps {
                max_images: 0,
                kinds: vec![biorouter::decision::types::DecisionKindTag::Binary],
                max_questions: 64,
                context_tokens: 4_096,
                max_concurrency: 2,
                max_request_bytes: None,
                local: true,
            }
        }
        async fn decide(
            &self,
            request: &biorouter::decision::DecisionRequest,
        ) -> biorouter::decision::DecisionResult<biorouter::decision::types::ModelVerdicts>
        {
            Ok(biorouter::decision::types::ModelVerdicts {
                verdicts: request
                    .questions
                    .keys()
                    .map(|name| biorouter::decision::types::QuestionVerdict {
                        question: name.clone(),
                        probabilities: [("yes".to_string(), 0.9), ("no".to_string(), 0.1)]
                            .into_iter()
                            .collect(),
                        source: biorouter::decision::ProbabilitySource::Native,
                        calibrated: true,
                        reported_choice: None,
                        raw: serde_json::Value::Null,
                    })
                    .collect(),
                usage: Default::default(),
                served_model: None,
            })
        }
    }

    struct OneChecker;

    #[async_trait::async_trait]
    impl biorouter::decision::model::DecisionModelSource for OneChecker {
        async fn list(&self) -> Vec<biorouter::decision::model::DecisionModelEntry> {
            vec![local_checker()]
        }
        async fn open(
            &self,
            _wanted: &biorouter::decision::DecisionModelRef,
        ) -> biorouter::decision::DecisionResult<Arc<dyn biorouter::decision::model::DecisionModel>>
        {
            Ok(Arc::new(YesChecker))
        }
    }

    struct AdmitEveryChat;

    #[async_trait::async_trait]
    impl biorouter::decision::DecisionUseGate for AdmitEveryChat {
        async fn check(
            &self,
            _: &biorouter::decision::DecisionSession,
            _: &dyn biorouter::decision::model::DecisionModel,
        ) -> biorouter::decision::DecisionResult<()> {
            Ok(())
        }
    }

    /// A subagent's later generation (here, a turn the daemon runs after its
    /// delegated run finished) that a monitor on it stops: the chat that
    /// started it collects an `incomplete` result whose summary opens with
    /// the monitor's reason, not a `completed` one built from the text the
    /// turn ended on, and the result carries the turn's decision marker.
    ///
    /// On the daemon's own runtime (`build_agent_runtime`, 16 MiB workers):
    /// the turn runs on a spawned worker, and a debug build's reply loop with
    /// a monitor point overflows tokio's default 2 MiB worker stack, which is
    /// not the stack the daemon gives it.
    #[test]
    fn a_later_child_turn_stopped_by_a_monitor_reads_incomplete() {
        use biorouter::agents::subagent_result::SubagentStatus;

        let result = run_monitored_child_followup("stop");

        assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
        assert!(
            result.summary.starts_with(
                "Stopped by monitor 'Task done' (set by the person): P 0.90 reached its \
                 threshold 0.50."
            ),
            "the reason is the summary's first line: {}",
            result.summary
        );
        assert!(
            result.summary.contains("on it"),
            "the turn's own words follow: {}",
            result.summary
        );
        assert!(result.stopped_by_monitor.is_some());
        assert_eq!(
            result.decisions.as_deref(),
            Some("Decision models: monitor 'Task done' checked 1 time (last P 0.90), fired"),
            "{result:?}"
        );
    }

    /// …and one whose monitor only notifies finishes `completed` with its own
    /// closing words: the monitor's notice and the decision marker, written
    /// after them, are not what the turn ended on.
    #[test]
    fn a_later_child_turn_a_monitor_did_not_stop_reads_completed() {
        use biorouter::agents::subagent_result::SubagentStatus;

        let result = run_monitored_child_followup("notify");

        assert_eq!(result.status, SubagentStatus::Completed, "{result:?}");
        assert_eq!(result.summary, "on it");
        assert!(result.stopped_by_monitor.is_none());
        assert_eq!(
            result.decisions.as_deref(),
            Some("Decision models: monitor 'Task done' checked 1 time (last P 0.90), fired"),
            "{result:?}"
        );
    }

    /// Run one daemon turn on a subagent whose delegated run is over, with a
    /// `turn_end` monitor "Task done" that takes `action` at P(yes) >= 0.5,
    /// and return the result the chat that started it collects.
    fn run_monitored_child_followup(action: &str) -> biorouter::agents::SubagentResult {
        let action = action.to_string();
        biorouter::execution::runtime::build_agent_runtime()
            .expect("an agent runtime")
            .block_on(monitored_child_followup(action))
    }

    async fn monitored_child_followup(action: String) -> biorouter::agents::SubagentResult {
        const BOUND: std::time::Duration = std::time::Duration::from_secs(20);

        let state = crate::state::AppState::new().await.unwrap();
        let work_dir = tempfile::TempDir::new().unwrap();
        let session = state
            .session_manager()
            .create_session(
                work_dir.path().to_path_buf(),
                "monitored child follow-up".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        // The delegated run is over and collected; the next turn is new work.
        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            "item-a-monitored-followup-parent",
            session.id.clone(),
            "delegated work",
            CancellationToken::new(),
        );
        biorouter::agents::subagent_handle::begin_child_turn(&handle.child_session_id);
        handle.complete(biorouter::agents::SubagentResult::from_error(
            "initial generation",
        ));
        let initial_generation = handle.child_turn_generation();

        let settings: biorouter::decision::settings::DecisionSettings =
            serde_json::from_value(serde_json::json!({
                "defaultModel": null,
                "monitors": [{
                    "id": "task-done",
                    "name": "Task done",
                    "question": {
                        "instructions": "Has the agent finished the delegated work?",
                        "kind": {"binary": {}}
                    },
                    "model": null,
                    "timing": "turn_end",
                    "threshold": 0.5,
                    "action": action,
                    "onError": "notify"
                }]
            }))
            .unwrap();
        biorouter::decision::settings::save(state.session_manager(), &session.id, settings)
            .await
            .expect("a valid monitor is stored");
        let agent = state.get_agent(session.id.clone()).await.unwrap();
        agent.set_decision_service(Arc::new(
            biorouter::decision::DecisionService::new(Arc::new(OneChecker))
                .with_use_gate(Arc::new(AdmitEveryChat))
                .with_default_model(None),
        ));
        agent
            .update_provider(Arc::new(RecordingProvider::default()), &session.id)
            .await
            .unwrap();
        let mut rx = session_events::subscribe(&session.id);

        let _started = start_turn(
            state.clone(),
            TurnRequest::new(session.id.clone(), Message::user().with_text("carry on")),
        )
        .await
        .unwrap();
        let seen = events_until_terminal(&mut rx, BOUND).await;
        assert!(seen.iter().any(is_terminal), "the turn ends: {seen:?}");

        let terminal = handle
            .terminal_generation()
            .expect("the follow-up's result is recorded for the chat that started it");
        assert_eq!(terminal.generation, initial_generation + 1);
        terminal.result
    }

    fn message_text_contains(
        message: &biorouter::conversation::message::Message,
        needle: &str,
    ) -> bool {
        message
            .content
            .iter()
            .filter_map(|c| c.as_text())
            .any(|t| t.contains(needle))
    }

    /// The chat is told what went wrong. An error's text can quote the chat, so the log is not.
    #[test]
    fn a_failed_reply_stream_is_logged_by_the_kind_of_its_error() {
        let sid = "stream-error-out-of-the-log";
        let mut told = session_events::subscribe(sid);
        let failed = async {
            let stream = futures::stream::iter(vec![Err(anyhow::anyhow!("zebraword"))]);
            drive_stream(
                sid,
                stream.boxed(),
                (
                    &CancellationToken::new(),
                    &crate::state::TurnStopRecord::detached(true),
                ),
                &mut Conversation::new_unvalidated(Vec::new()),
                None,
                &mut Vec::new(),
            )
            .await
        };
        assert!(biorouter_mcp::test_tracing::unmarked_after(
            &["turn: stream error: unknown"],
            failed
        ));
        let mut answered = Vec::new();
        while let Ok(event) = told.try_recv() {
            answered.push(format!("{event:?}"));
        }
        assert!(answered.concat().contains("zebraword"), "{answered:?}");
    }
}
