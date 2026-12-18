//! SUB-NN gates: delegation to subagents, at the edges and under stress.
//!
//! Everything here drives the real agent loop through the real `subagent` tool;
//! only the provider is scripted (see `subagent_support`). The questions are the
//! ones a user asks of a delegating agent: did the child run, did its result come
//! back attached to *its own* call, does a failure surface honestly, and does
//! cancelling the parent take the children with it.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

mod subagent_support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::agents::extension::{ExtensionConfig, PlatformExtensionContext};
use biorouter::agents::mcp_client::{McpClientTrait, McpMeta};
use biorouter::agents::workspace_extension::WorkspaceClient;
use biorouter::agents::{Agent, AgentConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::Message;
use biorouter::model::ModelConfig;
use biorouter::privacy::CallCapability;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use rmcp::model::{CallToolResult, Tool};
use serde_json::Value;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use subagent_support::{
    drain, structured_results, tool_responses, Call, Harness, ScriptedSubagentProvider,
};

fn call(id: &str, c: Call) -> (String, Call) {
    (id.to_string(), c)
}

fn shared_session_manager() -> Arc<SessionManager> {
    static SESSION_MANAGER: OnceLock<Arc<SessionManager>> = OnceLock::new();
    SESSION_MANAGER
        .get_or_init(|| {
            let data_dir = TempDir::new().expect("shared test data directory");
            let session_manager = Arc::new(SessionManager::new(data_dir.path().to_path_buf()));
            std::mem::forget(data_dir);
            session_manager
        })
        .clone()
}

/// The steer `steering_mid_delegation_costs_no_subagent_results` sends. A const
/// because both the test and the provider watching for it in context have to
/// spell it the same way.
const STEER: &str = "also summarise what each of them found";

/// The rendezvous a [`ParkedParentProvider`] gives the test driving it: the
/// parent announces that it has reached the boundary after its spawn batch, and
/// does not proceed until the test releases it.
///
/// ⚠ **This replaces a wall-clock `sleep`, and the difference is the whole
/// point.** A steer is only accepted while the turn's interrupt queue is open,
/// and the loop closes that queue in `close_and_drain` the moment it commits to
/// exiting — which is BEFORE it waits for its children. So a test that wants to
/// steer mid-delegation has to establish two things at once: the children are in
/// flight, and the parent has not yet reached its exit check. The old harness
/// tried to buy that window by sleeping 250 ms inside the parent's second
/// provider call, i.e. by out-running the loop. Under load the two detached
/// child tasks are not scheduled inside 250 ms, the parent reaches
/// `close_and_drain` first, and `try_queue_soft_interrupt` answers `TurnEnded`
/// — a failure that is about scheduler luck and not about the product.
/// Measured on `origin/main` at `1b199445`: 7 failures in 18 runs of this binary
/// with six copies of it running at once.
///
/// A `Notify` permit is stored when nothing is waiting yet, so neither half of
/// the handshake depends on which side arrives first.
struct ParentRendezvous {
    /// Signalled once, when the parent parks after its spawn batch.
    parked: tokio::sync::Notify,
    /// Awaited by that parked call; the test signals it after queueing a steer.
    release: tokio::sync::Notify,
}

impl ParentRendezvous {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            parked: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        })
    }

    /// Wait for the parent to reach the post-spawn boundary. The timeout is a
    /// liveness guard for a hung turn, never the thing that makes the ordering
    /// hold — that is the handshake itself.
    async fn await_parked(&self) {
        tokio::time::timeout(Duration::from_secs(30), self.parked.notified())
            .await
            .expect("the parent reaches the boundary after its spawn batch");
    }

    fn release(&self) {
        self.release.notify_one();
    }
}

/// A parent provider that PARKS at the boundary after the spawn batch instead of
/// sleeping there. See [`ParentRendezvous`].
struct ParkedParentProvider {
    inner: Arc<ScriptedSubagentProvider>,
    parent_calls: AtomicUsize,
    rendezvous: Arc<ParentRendezvous>,
    /// Set once a PARENT call is shown [`STEER`] in its context.
    ///
    /// Recorded here rather than counted as "one extra parent call", because the
    /// number of calls a turn makes after a steer is not a property of the steer:
    /// native supervision adds one of its own when the children report. What the
    /// test actually claims is that the model SAW the steer during this turn, and
    /// that is exactly what this observes.
    saw_steer: std::sync::atomic::AtomicBool,
}

impl ParkedParentProvider {
    /// Park the parent's FIRST post-spawn call, and only that one: the loop makes
    /// further calls once it consumes the steer and once the children report, and
    /// parking either would hang the turn on a release nobody sends.
    async fn park_after_spawn(&self, system_prompt: &str) {
        if system_prompt.contains("You are a specialized subagent") {
            return;
        }
        if self.parent_calls.fetch_add(1, Ordering::SeqCst) != 1 {
            return;
        }
        self.rendezvous.parked.notify_one();
        self.rendezvous.release.notified().await;
    }

    fn saw_steer(&self) -> bool {
        self.saw_steer.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Provider for ParkedParentProvider {
    async fn complete(
        &self,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        if !system_prompt.contains("You are a specialized subagent")
            && messages
                .iter()
                .any(|message| message.as_concat_text().contains(STEER))
        {
            self.saw_steer.store(true, Ordering::SeqCst);
        }
        self.park_after_spawn(system_prompt).await;
        self.inner.complete(system_prompt, messages, tools).await
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system_prompt, messages, tools).await
    }

    fn get_model_config(&self) -> ModelConfig {
        self.inner.get_model_config()
    }

    fn metadata() -> ProviderMetadata {
        ScriptedSubagentProvider::metadata()
    }

    fn get_name(&self) -> &str {
        "parked-parent-scripted-subagent"
    }
}

async fn harness(batch: Vec<(String, Call)>) -> Harness {
    let (harness, parked) = build_harness(batch, false).await;
    assert!(parked.is_none(), "a plain harness parks nothing");
    harness
}

/// A harness whose parent parks at the boundary after its spawn batch, plus the
/// handle that releases it and counts its calls.
async fn harness_with_parked_parent(
    batch: Vec<(String, Call)>,
) -> (Harness, Arc<ParkedParentProvider>) {
    let (harness, parked) = build_harness(batch, true).await;
    (harness, parked.expect("the parked parent was requested"))
}

async fn build_harness(
    batch: Vec<(String, Call)>,
    park_parent: bool,
) -> (Harness, Option<Arc<ParkedParentProvider>>) {
    std::env::set_var("BIOROUTER_SUBAGENT_MAX_TURNS", "3");

    let work_dir = TempDir::new().expect("test working directory");
    let session_manager = shared_session_manager();
    let config = AgentConfig::new(
        session_manager.clone(),
        PermissionManager::instance(),
        None,
        BioRouterMode::Auto,
    );
    let agent = Agent::with_config(config);
    let session = session_manager
        .create_session(
            work_dir.path().to_path_buf(),
            "subagent-stress".to_string(),
            SessionType::Hidden,
        )
        .await
        .expect("parent session is created");
    let scripted = Arc::new(ScriptedSubagentProvider::new(batch));
    let ledger = scripted.ledger.clone();
    let parked = park_parent.then(|| {
        Arc::new(ParkedParentProvider {
            inner: Arc::clone(&scripted),
            parent_calls: AtomicUsize::new(0),
            rendezvous: ParentRendezvous::new(),
            saw_steer: std::sync::atomic::AtomicBool::new(false),
        })
    });
    let provider: Arc<dyn Provider> = match parked.clone() {
        Some(parked) => parked,
        None => scripted,
    };
    agent
        .update_provider(provider, &session.id)
        .await
        .expect("scripted provider binds");
    agent
        .add_extension(ExtensionConfig::Builtin {
            name: "developer".to_string(),
            description: "Developer tools".to_string(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: vec![],
        })
        .await
        .expect("developer extension registers");

    (
        Harness {
            agent: Arc::new(agent),
            session_id: session.id,
            ledger,
            work_dir,
        },
        parked,
    )
}

#[derive(Debug)]
struct SpawnReceipt {
    call_id: String,
    handle: String,
    child_session_id: String,
}

#[derive(Debug)]
struct CollectedDelegation {
    status: String,
    summary: String,
    error: Option<String>,
}

fn result_text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|content| content.as_text().map(|text| text.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn spawn_receipts(messages: &[Message]) -> Vec<SpawnReceipt> {
    let structured = structured_results(messages);
    tool_responses(messages)
        .into_iter()
        .filter_map(|(call_id, text, is_error)| {
            let snapshot = structured.get(&call_id)?;
            let handle = snapshot.get("handle")?.as_str()?.to_string();
            let child_session_id = snapshot.get("child_session_id")?.as_str()?.to_string();

            assert!(!is_error, "background spawn {call_id} failed: {text}");
            assert!(
                text.contains("Subagent started in the background"),
                "spawn {call_id} must return the background contract: {text}"
            );
            assert!(
                text.contains(&handle),
                "spawn omitted handle {handle}: {text}"
            );
            assert!(
                text.contains(&child_session_id),
                "spawn omitted child session {child_session_id}: {text}"
            );
            assert!(
                text.contains("workspace_watch") && text.contains("workspace_read_conversation"),
                "spawn must teach the parent how to collect the child: {text}"
            );

            Some(SpawnReceipt {
                call_id,
                handle,
                child_session_id,
            })
        })
        .collect()
}

async fn workspace_call(
    workspace: &WorkspaceClient,
    parent_session_id: &str,
    name: &str,
    arguments: Value,
) -> CallToolResult {
    let arguments = serde_json::from_value(arguments).expect("workspace arguments are an object");
    let result = workspace
        .call_tool(
            name,
            Some(arguments),
            McpMeta::new(parent_session_id, CallCapability::public_enforced())
                .with_workspace_child_scope_only(true),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|error| panic!("{name} transport failed: {error}"));
    let text = result_text(&result);
    assert_ne!(
        result.is_error,
        Some(true),
        "{name} rejected the parent's direct child: {text}"
    );
    result
}

async fn collect_delegations(
    h: &subagent_support::Harness,
    messages: &[Message],
) -> HashMap<String, CollectedDelegation> {
    let receipts = spawn_receipts(messages);
    assert!(
        !receipts.is_empty(),
        "the parent turn did not return any background delegation handles"
    );

    let workspace = WorkspaceClient::new(PlatformExtensionContext {
        extension_manager: None,
        session_manager: h.agent.config.session_manager.clone(),
    })
    .expect("workspace collector starts");
    let child_session_ids: Vec<_> = receipts
        .iter()
        .map(|receipt| receipt.child_session_id.clone())
        .collect();
    let watch = workspace_call(
        &workspace,
        &h.session_id,
        "workspace_watch",
        serde_json::json!({
            "session_ids": child_session_ids,
            "mode": "all",
            "timeout_s": 10
        }),
    )
    .await;
    let watch_text = result_text(&watch);
    assert!(
        watch_text.contains("Completed:"),
        "workspace_watch did not collect the delegated batch: {watch_text}"
    );
    let parent_turn_text = messages
        .iter()
        .map(Message::as_concat_text)
        .collect::<Vec<_>>()
        .join("\n");

    let mut collected = HashMap::new();
    for receipt in receipts {
        let handle =
            biorouter::agents::subagent_handle::get_for_session(&h.session_id, &receipt.handle)
                .unwrap_or_else(|| {
                    panic!(
                        "spawn response {} named missing child {}",
                        receipt.call_id, receipt.child_session_id
                    )
                });
        assert_eq!(handle.child_session_id, receipt.child_session_id);
        assert!(
            handle.latest_generation_collected(),
            "workspace_watch returned without collecting {}",
            receipt.child_session_id
        );
        let result = handle
            .result()
            .unwrap_or_else(|| panic!("{} has no terminal result", receipt.child_session_id));
        let collected_before_watch = parent_turn_text.contains(&result.summary);
        assert!(
            watch_text.contains(&receipt.child_session_id),
            "workspace_watch omitted {}: {watch_text}",
            receipt.child_session_id
        );
        if collected_before_watch {
            assert!(
                parent_turn_text.contains(&result.summary),
                "native parent supervision collected {} without injecting its exact result",
                receipt.child_session_id
            );
            assert!(
                watch_text.contains(&result.summary) || watch_text.contains("already idle"),
                "a previously collected child was neither repeated nor identified as idle: {watch_text}"
            );
        } else {
            assert!(
                watch_text.contains(&result.summary),
                "workspace_watch did not return the exact result for {}: {watch_text}",
                receipt.child_session_id
            );
        }

        let read = workspace_call(
            &workspace,
            &h.session_id,
            "workspace_read_conversation",
            serde_json::json!({
                "session_id": receipt.child_session_id,
                "view": "summary"
            }),
        )
        .await;
        let read_text = result_text(&read);
        assert!(
            read_text.contains(&result.summary),
            "workspace_read_conversation did not return the exact child outcome: {read_text}"
        );

        let previous = collected.insert(
            receipt.call_id.clone(),
            CollectedDelegation {
                status: result.status.as_str().to_string(),
                summary: result.summary,
                error: result.error,
            },
        );
        assert!(previous.is_none(), "duplicate delegation call id");
    }
    collected
}

/// SUB: a single delegation runs the child and returns its summary, attached to
/// the call that asked for it.
#[tokio::test]
async fn a_single_subagent_runs_and_returns_its_own_summary() {
    let h = harness(vec![call("only", Call::sub("solo", "ok:solo"))]).await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(responses.len(), 1, "one call, one response: {responses:?}");
    let (id, text, is_error) = &responses[0];
    assert_eq!(id, "only");
    assert!(!is_error, "a clean background spawn is not an error");
    assert!(
        text.contains("Subagent started in the background"),
        "the spawn returns a supervision handle: {text}"
    );

    let collected = collect_delegations(&h, &messages).await;
    let only = &collected["only"];
    assert_eq!(only.status, "completed");
    assert!(
        only.summary.contains("child solo done"),
        "the parent's watch/read round trip returns the child's own summary: {}",
        only.summary
    );
    assert_eq!(h.ledger.distinct_started(), vec!["ok:solo".to_string()]);
}

/// The side panel's source of truth, end to end: once a batch has finished, the
/// roster lists every child with the status its run ended in, each child's row
/// carries its durable spawn and outcome records (so the status survives a
/// daemon restart, when the in-memory handle is gone), and nothing was written
/// onto the PARENT's row.
#[tokio::test]
async fn the_roster_reports_each_finished_child_from_its_own_records() {
    use biorouter::agents::subagent_roster::{
        read_outcome_record, read_spawn_record, session_subagents, SubagentRunStatus,
        SUBAGENT_OUTCOME_STATE,
    };

    let h = harness(vec![
        call("fine", Call::sub("fine", "ok:fine")),
        call("broken", Call::sub("broken", "fail:broken")),
    ])
    .await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");
    let collected = collect_delegations(&h, &messages).await;
    assert_eq!(collected["fine"].status, "completed");
    assert_eq!(collected["broken"].status, "error");

    let sm = h.agent.config.session_manager.clone();
    let roster = session_subagents(&sm, &h.session_id)
        .await
        .expect("the roster reads");
    assert_eq!(roster.parent_session_id, h.session_id);
    assert_eq!(roster.subagents.len(), 2, "{:?}", roster.subagents);
    assert!(
        roster
            .subagents
            .windows(2)
            .all(|pair| pair[0].created_at <= pair[1].created_at),
        "oldest first"
    );

    let fine = roster
        .subagents
        .iter()
        .find(|row| row.status == SubagentRunStatus::Completed)
        .expect("the finished child reads as completed");
    assert!(
        fine.result_line
            .as_deref()
            .is_some_and(|line| line.contains("child fine done")),
        "{fine:?}"
    );
    assert!(
        fine.name.contains("fine"),
        "the label, without its prefix: {}",
        fine.name
    );
    assert!(!fine.name.starts_with("Subagent: "));
    assert!(fine.ended_at.is_some() && fine.elapsed_seconds.is_some());
    assert!(fine.message_count > 0);

    let broken = roster
        .subagents
        .iter()
        .find(|row| row.status == SubagentRunStatus::Failed)
        .expect("the aborted child reads as failed");
    assert!(broken.result_line.is_some(), "{broken:?}");

    for row in &roster.subagents {
        let child = sm.get_session(&row.session_id, false).await.unwrap();
        let outcome = read_outcome_record(&child.extension_data)
            .unwrap_or_else(|| panic!("{} has no durable outcome record", row.session_id));
        assert_eq!(outcome.status, row.status, "the record agrees with the row");
        let spawn = read_spawn_record(&child.extension_data)
            .unwrap_or_else(|| panic!("{} has no spawn record", row.session_id));
        assert_eq!(spawn.role, None);
        assert_eq!(spawn.phase_id, None);
        // Headless: no daemon services, so the record's knowledge bases are the
        // empty set the spawn-context message lists as "(none)".
        assert!(spawn.knowledge_bases.is_empty());
        assert!(spawn.skills.is_empty());
        // The runtime profile it was installed beside is still there.
        assert!(!row.extensions.is_empty(), "{row:?}");
    }

    let parent = sm.get_session(&h.session_id, false).await.unwrap();
    assert!(
        !serde_json::to_string(&parent.extension_data)
            .unwrap()
            .contains(SUBAGENT_OUTCOME_STATE),
        "a child's outcome must never be written onto its parent's row"
    );
}

/// SUB: several DIFFERENT subagents in one batch. The headline requirement —
/// every result must stay welded to the call that asked for it.
#[tokio::test]
async fn parallel_subagents_keep_their_results_separate() {
    let h = harness(vec![
        call("alpha", Call::sub("alpha", "ok:alpha")),
        call("beta", Call::sub("beta", "ok:beta")),
        call("gamma", Call::sub("gamma", "ok:gamma")),
    ])
    .await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(responses.len(), 3, "every call answered: {responses:?}");

    for (id, text, is_error) in &responses {
        assert!(!is_error, "{id} should start cleanly: {text}");
        assert!(
            text.contains("Subagent started in the background"),
            "response {id} carries the background handle contract: {text}"
        );
    }

    let collected = collect_delegations(&h, &messages).await;
    assert_eq!(collected.len(), 3, "every spawned child was collected");
    for (id, result) in &collected {
        assert_eq!(result.status, "completed", "{id}: {}", result.summary);
        assert!(
            result.summary.contains(&format!("child {id} done")),
            "collected result {id} carries {id}'s summary, not a sibling's: {}",
            result.summary
        );
        // Cross-talk check: no other child's summary leaked into this result.
        for other in ["alpha", "beta", "gamma"] {
            if other != id {
                assert!(
                    !result.summary.contains(&format!("child {other} done")),
                    "result {id} leaked {other}'s summary: {}",
                    result.summary
                );
            }
        }
    }

    let mut started = h.ledger.distinct_started();
    started.sort();
    assert_eq!(started, vec!["ok:alpha", "ok:beta", "ok:gamma"]);
}

/// SUB: a child cannot spawn a child. It is refused, the refusal reaches the
/// child as an ordinary tool error, and the child still returns a summary — the
/// recursion stops without taking the run down with it.
#[tokio::test]
async fn a_subagent_cannot_spawn_a_subagent_and_fails_cleanly() {
    let h = harness(vec![call("nester", Call::sub("nester", "nest:nester"))]).await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(responses.len(), 1);
    let (_, text, is_error) = &responses[0];
    assert!(
        !is_error,
        "starting the child must not fail the parent's call: {text}"
    );
    let collected = collect_delegations(&h, &messages).await;
    let nester = &collected["nester"];
    assert_eq!(nester.status, "completed");
    assert!(
        nester.summary.contains("could not nest"),
        "the child reported the refusal through watch/read: {}",
        nester.summary
    );

    // The grandchild never ran: only the child's own script was ever started.
    let started = h.ledger.distinct_started();
    assert_eq!(
        started,
        vec!["nest:nester".to_string()],
        "a grandchild must never start: {started:?}"
    );
}

/// SUB: three ways a child can go wrong, all in one batch — each surfaces
/// honestly and none of them swallows the others.
#[test]
fn failing_silent_and_slow_children_all_surface() {
    biorouter::execution::runtime::build_agent_runtime()
        .expect("agent runtime builds")
        .block_on(async {
            tokio::spawn(async {
                let h = harness(vec![
                    call("broken", Call::sub("broken", "fail:broken")),
                    call("mute", Call::sub("mute", "silent:mute")),
                    call("plodder", Call::sub("plodder", "slow:plodder:400")),
                ])
                .await;
                let messages = drain(&h.agent, &h.session_id)
                    .await
                    .expect("turn completes");

                let responses = tool_responses(&messages);
                assert_eq!(responses.len(), 3, "nothing vanished: {responses:?}");
                assert!(
                    responses.iter().all(|(_, text, is_error)| !is_error
                        && text.contains("Subagent started in the background")),
                    "all three calls must return supervision handles: {responses:?}"
                );
                let collected = collect_delegations(&h, &messages).await;

                let broken = &collected["broken"];
                assert!(
                    broken.status == "error",
                    "SUB-02: workspace_watch/read must identify an aborted child as an error: {}",
                    broken.summary
                );
                assert!(
                    broken.summary.contains("Subagent failed"),
                    "the failure says so in words: {}",
                    broken.summary
                );
                assert!(
                    broken.error.as_deref().is_some_and(
                        |error| error.contains("scripted provider failure for child broken")
                    ),
                    "and names the underlying cause: {}",
                    broken.summary
                );

                // A child that only ever calls tools and never writes a summary. It runs out
                // of turns, and the loop's own stop notice is what comes back.
                //
                // SUB-03 (documented, unfixed): that notice is an ordinary assistant text
                // message, so the envelope grades this run `completed`. The prose is honest
                // — it says outright that it stopped for the cap, "not because the task is
                // necessarily complete" — and this test pins that the parent receives it
                // verbatim, which is what lets the model react. The *status* is the part
                // that overstates, and correcting it needs a structural signal the agent
                // loop does not yet emit for a turn-limit stop. Pinned as-is so the day the
                // loop grows that signal, this assertion is the thing that fails and points
                // at the envelope.
                let mute = &collected["mute"];
                assert!(
                    mute.summary.contains("action limit for this turn"),
                    "the turn-cap stop notice must reach the parent verbatim: {}",
                    mute.summary
                );
                assert_eq!(
                    mute.status, "completed",
                    "SUB-03: a turn-capped child still grades `completed`; see the comment above"
                );
                assert!(
                    !mute.summary.contains("No text content in last message"),
                    "never the old lossy placeholder: {}",
                    mute.summary
                );

                let plodder = &collected["plodder"];
                assert_eq!(plodder.status, "completed");
                assert!(plodder.summary.contains("child plodder done"));
            })
            .await
            .expect("delegation test runs on an agent worker");
        });
}

/// SUB: many children at once. Nothing is lost, nothing crosses over, and the
/// concurrency cap is respected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wide_batch_of_subagents_loses_nothing() {
    const WIDTH: usize = 12;
    let batch: Vec<_> = (0..WIDTH)
        .map(|i| {
            let name = format!("w{i}");
            call(&name.clone(), Call::sub(&name, &format!("ok:{name}")))
        })
        .collect();

    let h = harness(batch).await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(
        responses.len(),
        WIDTH,
        "every one of {WIDTH} subagents returned a handle: {responses:?}"
    );
    for (id, text, is_error) in &responses {
        assert!(!is_error, "{id} failed to start: {text}");
        assert!(
            text.contains("Subagent started in the background"),
            "{id} did not return a supervision handle: {text}"
        );
    }

    let collected = collect_delegations(&h, &messages).await;
    assert_eq!(collected.len(), WIDTH, "every child result was collected");
    for (id, result) in &collected {
        assert_eq!(result.status, "completed", "{id}: {}", result.summary);
        assert!(
            result.summary.contains(&format!("child {id} done")),
            "{id} got somebody else's answer: {}",
            result.summary
        );
    }

    assert_eq!(
        h.ledger.distinct_started().len(),
        WIDTH,
        "every child actually ran"
    );

    // The fork-bomb guard's default ceiling is 8 concurrent subagents.
    let peak = h.ledger.peak();
    assert!(
        peak <= 8,
        "concurrency cap breached: {peak} children ran at once"
    );
}

/// SUB: a batch that mixes delegation with ordinary parallel tool calls — the
/// two dispatch paths coexist and each result still lands on its own call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subagents_and_ordinary_tools_share_a_batch() {
    let h = harness(vec![
        call("sub_one", Call::sub("sub_one", "ok:sub_one")),
        call("shell_one", Call::Shell("echo shell-one-ran".into())),
        call("sub_two", Call::sub("sub_two", "ok:sub_two")),
        call("shell_two", Call::Shell("echo shell-two-ran".into())),
    ])
    .await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(responses.len(), 4, "all four answered: {responses:?}");

    let by_id = |want: &str| {
        responses
            .iter()
            .find(|(id, ..)| id == want)
            .unwrap_or_else(|| panic!("no response for {want}"))
            .1
            .clone()
    };
    assert!(by_id("sub_one").contains("Subagent started in the background"));
    assert!(by_id("sub_two").contains("Subagent started in the background"));
    assert!(by_id("shell_one").contains("shell-one-ran"));
    assert!(by_id("shell_two").contains("shell-two-ran"));

    let collected = collect_delegations(&h, &messages).await;
    assert_eq!(collected.len(), 2);
    assert!(collected["sub_one"].summary.contains("child sub_one done"));
    assert!(collected["sub_two"].summary.contains("child sub_two done"));
}

/// SUB: the user steers while subagents are in flight. A soft interrupt must
/// not cost the delegated work — every child still reports, and the steer lands
/// in the same turn.
///
/// ⚠ **Both preconditions are established by a handshake, never by a sleep.**
/// See [`ParentRendezvous`] for what the wall-clock version measured instead
/// (scheduler luck) and how often it was wrong. The parent is parked inside its
/// post-spawn provider call for the whole middle of this test, which is what
/// makes "the children are in flight" and "the turn's steer window is still
/// open" simultaneously true rather than merely likely.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steering_mid_delegation_costs_no_subagent_results() {
    let (h, parked) = harness_with_parked_parent(vec![
        call("left", Call::sub("left", "slow:left:600")),
        call("right", Call::sub("right", "slow:right:600")),
    ])
    .await;

    let agent = h.agent.clone();
    let session_id = h.session_id.clone();
    let turn = tokio::spawn(async move { drain(&agent, &session_id).await });

    // 1. The spawn batch has dispatched and the parent is parked, so the loop
    //    cannot reach the exit check that closes the interrupt queue.
    parked.rendezvous.await_parked().await;
    // 2. Both children really are inside the provider. Bounded only as a hung-run
    //    guard: the parent is parked, so nothing is racing this.
    tokio::time::timeout(Duration::from_secs(30), async {
        while h.ledger.distinct_started().len() != 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("both children reach the provider while the parent is parked");
    // 3. Steer, with the window provably open.
    h.agent
        .try_queue_soft_interrupt(STEER.to_string(), None)
        .expect("the parent turn is still accepting a steer while its children run");
    parked.rendezvous.release();

    let messages = turn
        .await
        .expect("turn task joins")
        .expect("turn completes");

    let responses = tool_responses(&messages);
    assert_eq!(
        responses.len(),
        2,
        "steering must not drop a delegation handle: {responses:?}"
    );
    let collected = collect_delegations(&h, &messages).await;
    assert!(collected["left"].summary.contains("child left done"));
    assert!(collected["right"].summary.contains("child right done"));

    let steer_landed = messages
        .iter()
        .filter(|m| m.role == rmcp::model::Role::User)
        .flat_map(|m| m.content.iter())
        .any(|c| match c {
            biorouter::conversation::message::MessageContent::Text(t) => t.text.contains(STEER),
            _ => false,
        });
    assert!(steer_landed, "the steer reached the conversation");
    assert!(
        !h.agent.has_soft_interrupts(),
        "the queued steer was consumed, not left pending"
    );
    // The claim in this test's name that the old timing could not check: the steer
    // was answered INSIDE this turn. `close_and_drain` finds it at the exit check,
    // reopens the loop for one more step, and that step puts it in the model's
    // context. A turn that merely persisted it on the way out — which is what
    // happens whenever the steer lands after the exit check — would still satisfy
    // every assertion above, because `settle_soft_interrupts_for_turn` persists
    // and yields it either way.
    assert!(
        parked.saw_steer(),
        "the steer must reach the model in this turn, not be carried over past its end"
    );
}

/// Issue #56 DR-26 / Task 50 Step 2: **a subagent inherits its parent's
/// cross-affiliation grants and can never exceed them.**
///
/// The inheritance is `privacy::grant::is_granted`'s walk up
/// `sessions.parent_session_id`, and this is the end-to-end half of it: that
/// walk is only meaningful if a REAL delegation stamps that column, and only
/// safe if a spawn manufactures no authority of its own. Both are asserted here,
/// against a child this run actually created.
///
/// ⚠ **The mint side is deliberately NOT here, and could not be.** Writing a
/// grant requires naming `privacy::grant`'s `UserCrossAffiliationGrant`, and
/// Task 49's `the_proof_of_user_is_constructed_in_exactly_one_place` fails the
/// build for any file under `crates/` outside that module and the one HTTP
/// handler whose *code* mentions it — an integration binary cannot mint one,
/// which is the control working. (That audit skips comments, so this paragraph
/// may name the type; it did not until review found it scanning whole files, and
/// the contortion of writing a comment that avoids a word is exactly the tax a
/// comment-blind audit charges. `grant::record_for_test` is `#[cfg(test)]
/// pub(crate)`, so it is not reachable from an integration binary either —
/// making it reachable is the one repair that would actually cost something.)
///
/// So the granted-parent direction lives in
/// `privacy::grant::tests::a_subagent_inherits_its_parents_grants_and_the_parent_inherits_nothing`,
/// where `record_for_test` IS reachable, and it is the discriminating half: the
/// "nothing is granted" assertions below would pass equally against an
/// `is_granted` that returned `false` unconditionally. What that test cannot
/// see, and this one can, is whether production ever links the child to the
/// parent at all: with `parent_session_id` unstamped, the walk silently finds
/// nothing and every inheritance assertion elsewhere stays green while the
/// feature is dead.
///
/// ⚠ **Residual, on the gate's own wording.** "A child cannot hold a grant its
/// parent lacks" is not what `is_granted` enforces: its walk reads *upward*, so
/// a grant recorded directly on a child is honoured for that child and invisible
/// to the parent. Nothing in production mints one there — the single writer is
/// an HTTP handler behind `X-User-Action`, i.e. the user — so it is latent
/// rather than live, and narrowing the walk to "the ancestor chain must hold it"
/// would silently void an approval a user gave at the point of refusal inside a
/// subagent's turn. What IS enforced, and what this test asserts, is the half
/// DR-26 states: a spawn manufactures no authority of its own.
#[tokio::test]
async fn a_subagent_is_linked_to_its_parent_and_gains_no_grant_by_being_spawned() {
    let h = harness(vec![call("only", Call::sub("solo", "ok:solo"))]).await;
    let messages = drain(&h.agent, &h.session_id)
        .await
        .expect("turn completes");
    let collected = collect_delegations(&h, &messages).await;
    assert!(collected["only"].summary.contains("child solo done"));

    let sm = &h.agent.config.session_manager;
    // `list_sessions()` is the History projection and filters `sub_agent` rows
    // out; asking for the type explicitly is what makes an absent child
    // distinguishable from a hidden one.
    let children: Vec<_> = sm
        .list_sessions_by_types(&[biorouter::session::session_manager::SessionType::SubAgent])
        .await
        .expect("the session store is readable")
        .into_iter()
        .filter(|s| s.parent_session_id.as_deref() == Some(h.session_id.as_str()))
        .collect();
    assert_eq!(
        children.len(),
        1,
        "a delegation must stamp exactly one child with this parent's id; without \
         that column the grant walk has nothing to climb, and 'a subagent inherits \
         its parent's grants' is true of nothing"
    );
    let child = &children[0];
    assert_ne!(child.id, h.session_id);

    // Nobody granted anything, so nothing is granted — at the parent, at the
    // child, and for every shape of model affiliation the triple can take. A
    // spawn is not a way to acquire authority.
    let institution = biorouter::privacy::affiliation::ModelAffiliation::institution(
        biorouter::privacy::affiliation::InstitutionId::new("ucsf"),
    );
    for model in [
        None,
        Some(biorouter::privacy::affiliation::ModelAffiliation::Local),
        Some(institution),
    ] {
        for session in [h.session_id.as_str(), child.id.as_str()] {
            assert!(
                !biorouter::privacy::grant::is_granted(sm, session, "ucsfomopagent", model).await,
                "session {session} holds a cross-affiliation grant for {model:?} that no \
                 user ever gave"
            );
        }
    }
}

/// How many parent requests an [`UnsupervisingParent`] answers before it gives up on the
/// turn. Far above the bound the loop keeps, so reaching it means there is no bound.
const GIVE_UP_AFTER: usize = 40;

/// A parent that never supervises. After its spawn batch it ends every reply without
/// collecting its subagent: with the text "Done.", or, when `final_output` is set, with a
/// call to the workflow's final-output tool. Past [`GIVE_UP_AFTER`] requests it trips
/// `give_up`, so a build whose supervision reminders have no bound ends the test with a
/// count rather than a hang.
struct UnsupervisingParent {
    inner: Arc<ScriptedSubagentProvider>,
    parent_calls: AtomicUsize,
    give_up: CancellationToken,
    final_output: bool,
    /// The words of every message each parent request was sent, one entry per request.
    seen: std::sync::Mutex<Vec<String>>,
    /// When set, the subagent's first request waits for this before it answers, so the
    /// subagent is still running for as long as a test needs.
    hold_child: Option<Arc<tokio::sync::Notify>>,
    child_held: std::sync::atomic::AtomicBool,
    /// When set, parent request number `.0` (0 is the spawn) parks on `.1` before it
    /// answers.
    park_at: Option<(usize, Arc<ParentRendezvous>)>,
}

impl UnsupervisingParent {
    fn new(final_output: bool) -> Self {
        Self {
            inner: Arc::new(ScriptedSubagentProvider::new(vec![call(
                "lone",
                Call::sub("lone", "ok:lone"),
            )])),
            parent_calls: AtomicUsize::new(0),
            give_up: CancellationToken::new(),
            final_output,
            seen: std::sync::Mutex::new(Vec::new()),
            hold_child: None,
            child_held: std::sync::atomic::AtomicBool::new(false),
            park_at: None,
        }
    }

    fn requests(&self) -> usize {
        self.parent_calls.load(Ordering::SeqCst)
    }

    /// The words parent request `index` was sent.
    fn request_words(&self, index: usize) -> String {
        self.seen
            .lock()
            .unwrap()
            .get(index)
            .cloned()
            .unwrap_or_else(|| panic!("no parent request {index}"))
    }
}

#[async_trait]
impl Provider for UnsupervisingParent {
    async fn complete(
        &self,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        if system_prompt.contains("You are a specialized subagent") {
            if let Some(hold) = &self.hold_child {
                if !self.child_held.swap(true, Ordering::SeqCst) {
                    hold.notified().await;
                }
            }
            return self.inner.complete(system_prompt, messages, tools).await;
        }
        self.seen.lock().unwrap().push(
            messages
                .iter()
                .map(|message| message.as_concat_text())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let call = self.parent_calls.fetch_add(1, Ordering::SeqCst);
        if let Some((at, rendezvous)) = &self.park_at {
            if call == *at {
                rendezvous.parked.notify_one();
                rendezvous.release.notified().await;
            }
        }
        if call == 0 {
            return self.inner.complete(system_prompt, messages, tools).await;
        }
        if call + 1 >= GIVE_UP_AFTER {
            self.give_up.cancel();
        }
        let reply = if self.final_output {
            // A different answer each time, so no repeat guard ends the turn first.
            Message::assistant().with_tool_request(
                format!("final-{call}"),
                Ok(rmcp::model::CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "workflow__final_output".into(),
                    arguments: Some(rmcp::object!({ "answer": format!("done {call}") })),
                }),
            )
        } else {
            Message::assistant().with_text("Done.")
        };
        Ok((
            reply,
            ProviderUsage::new(
                "mock-model".to_string(),
                biorouter::providers::base::Usage::new(Some(10), Some(5), Some(15)),
            ),
        ))
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system_prompt, messages, tools).await
    }

    fn get_model_config(&self) -> ModelConfig {
        self.inner.get_model_config()
    }

    fn metadata() -> ProviderMetadata {
        ScriptedSubagentProvider::metadata()
    }

    fn get_name(&self) -> &str {
        "unsupervising-parent"
    }
}

/// Start one turn of `parent`, a parent that never supervises its one subagent, with the
/// action limit far above the bound under test. The turn runs in its own task, which
/// returns every message the turn yielded; `parent.give_up` is its Stop.
async fn start_unsupervising_parent(
    parent: Arc<UnsupervisingParent>,
) -> (Harness, tokio::task::JoinHandle<Vec<Message>>) {
    let h = harness(vec![call("lone", Call::sub("lone", "ok:lone"))]).await;
    h.agent
        .update_provider(parent.clone(), &h.session_id)
        .await
        .expect("the unsupervising parent binds");
    if parent.final_output {
        h.agent
            .add_final_output_tool(biorouter::workflow::Response {
                json_schema: Some(serde_json::json!({
                    "type": "object",
                    "properties": { "answer": { "type": "string" } },
                    "required": ["answer"]
                })),
            })
            .await;
    }

    let agent = h.agent.clone();
    let session_id = h.session_id.clone();
    let give_up = parent.give_up.clone();
    let turn = tokio::spawn(async move {
        use futures::StreamExt;
        let stream = agent
            .reply(
                Message::user().with_text("delegate the work"),
                biorouter::agents::SessionConfig {
                    id: session_id,
                    schedule_id: None,
                    max_turns: Some(200),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                Some(give_up),
            )
            .await
            .expect("the turn starts");
        tokio::pin!(stream);
        let mut out = Vec::new();
        while let Some(event) = stream.next().await {
            if let biorouter::agents::AgentEvent::Message(message) =
                event.expect("the turn does not error")
            {
                out.push(message);
            }
        }
        out
    });
    (h, turn)
}

/// Every message a turn [`start_unsupervising_parent`] started yielded, once it ends.
async fn turn_messages(turn: tokio::task::JoinHandle<Vec<Message>>) -> Vec<Message> {
    tokio::time::timeout(Duration::from_secs(120), turn)
        .await
        .expect("the turn ends")
        .expect("the turn's task does not panic")
}

/// One whole turn of a parent that never supervises its one subagent. The parent's
/// provider, and every message the turn yielded.
async fn run_unsupervising_parent(
    final_output: bool,
) -> (Harness, Arc<UnsupervisingParent>, Vec<Message>) {
    let parent = Arc::new(UnsupervisingParent::new(final_output));
    let (h, turn) = start_unsupervising_parent(parent.clone()).await;
    let messages = turn_messages(turn).await;
    (h, parent, messages)
}

/// Wait until the turn is waiting for its subagents itself with `requests` parent
/// requests made. A liveness bound, never what orders the test: the loop enters the wait
/// only after the reply that spent the reminders.
async fn await_supervision_wait(h: &Harness, parent: &UnsupervisingParent, requests: usize) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !(parent.requests() == requests
            && h.agent.loop_phase_snapshot().0
                == biorouter::agents::loop_phase::LoopPhase::SupervisionWait)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the turn waits for its subagent after {requests} requests (made {}, phase {:?})",
            parent.requests(),
            h.agent.loop_phase_snapshot().0
        )
    });
}

/// A message's words: its text, and the words of any notice it carries for the person.
fn words(message: &Message) -> String {
    let notices = message.content.iter().filter_map(|content| match content {
        biorouter::conversation::message::MessageContent::SystemNotification(notice) => {
            Some(notice.msg.clone())
        }
        _ => None,
    });
    std::iter::once(message.as_concat_text())
        .chain(notices)
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the parent's stored conversation holds, as words, in order.
async fn stored_texts(h: &Harness) -> Vec<String> {
    h.agent
        .config
        .session_manager
        .get_session(&h.session_id, true)
        .await
        .expect("the parent's session reads")
        .conversation
        .expect("the parent has a conversation")
        .messages()
        .iter()
        .map(words)
        .collect()
}

/// The words the subagent's result carries once the parent's chat holds it.
const LONE_RESULT: &str = "child lone done";
/// What the person is told while the turn waits for its one subagent.
const WAITING_NOTICE: &str = "Waiting for 1 subagent this chat started";

/// The shared checks: two reminders and no more, the subagent's result collected into the
/// parent's chat by the turn itself, the person told what the turn waited for, and the
/// model asked once more with the result in front of it, so its answer can use it.
async fn assert_supervision_was_bounded(
    h: &Harness,
    parent: &UnsupervisingParent,
    messages: &[Message],
) {
    let requests = parent.requests();
    assert!(
        !parent.give_up.is_cancelled(),
        "the parent was reminded to supervise without a bound: {requests} requests in one turn"
    );
    // The spawn, the reply that ignored the subagent, one reply to each of the two
    // reminders the loop sends before it stops asking, and the reply written once the loop
    // collected the result.
    assert_eq!(requests, 5, "parent requests in the turn");
    for index in 0..4 {
        assert!(
            !parent.request_words(index).contains(LONE_RESULT),
            "request {index} is sent before the result is collected"
        );
    }
    let last = parent.request_words(4);
    assert!(
        last.contains(LONE_RESULT),
        "the last request carries the collected result, so the answer can use it: {last}"
    );
    assert!(
        last.contains("Biorouter collected them for you"),
        "and tells the model so: {last}"
    );

    let stored = stored_texts(h).await;
    let reminders = stored
        .iter()
        .filter(|text| text.contains("still require supervision"))
        .count();
    assert_eq!(reminders, 2, "reminders stored: {stored:#?}");
    assert!(
        stored
            .iter()
            .any(|text| text.contains("reached a terminal result") && text.contains(LONE_RESULT)),
        "the subagent's result is collected into the parent's chat: {stored:#?}"
    );
    assert!(
        stored.iter().any(|text| text.contains(WAITING_NOTICE)),
        "the person is told what the turn waits for: {stored:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| words(message).contains(WAITING_NOTICE)),
        "and sees it live"
    );
    for handle in biorouter::agents::subagent_handle::list_for_session(&h.session_id) {
        assert!(
            handle.latest_generation_collected(),
            "{} is left uncollected",
            handle.child_session_id
        );
    }
}

/// SUB: a parent that ends its reply without collecting its subagent is reminded, and the
/// reminders are bounded. Before the bound a model that kept answering "Done." was
/// re-prompted without end (1,758 requests in 180 seconds on a fake model). Now, after two
/// reminders, the turn stops asking, collects the result into the chat itself, and asks
/// the model once more with the result in front of it, with no person needed.
#[tokio::test]
async fn a_parent_that_never_supervises_gets_two_reminders_and_its_result_is_still_collected() {
    let (h, parent, messages) = run_unsupervising_parent(false).await;
    assert_supervision_was_bounded(&h, &parent, &messages).await;
}

/// SUB: the same bound when the parent offers a structured final output instead of text:
/// the output is held back while a subagent is uncollected, and the reminders that sends
/// count toward the same bound. Once the loop has collected the result, the output the
/// model writes with it in front of it is the turn's answer, so a scheduled or
/// command-line run still ends with its structured output.
#[tokio::test]
async fn a_structured_final_output_that_ignores_its_subagent_is_bounded_the_same_way() {
    let (h, parent, messages) = run_unsupervising_parent(true).await;
    assert_supervision_was_bounded(&h, &parent, &messages).await;
    let answer = messages
        .last()
        .map(|message| message.as_concat_text())
        .unwrap_or_default();
    assert!(
        answer.contains("done 4"),
        "the turn ends with the structured output written after the result was collected \
         (request 4), not with nothing: {:#?}",
        messages.iter().map(words).collect::<Vec<_>>()
    );
    for held in ["done 1", "done 2", "done 3"] {
        assert!(
            !messages
                .iter()
                .any(|message| message.as_concat_text().contains(held)),
            "an output written before the result was collected ({held}) is never shown"
        );
    }
}

/// The steer the tests below type while the turn is busy.
const SUPERVISION_STEER: &str = "summarise what you have so far";

/// SUB: a steer the person types while the turn waits for its subagent ends the wait and
/// is answered in the same turn (the reply stream goes on; no runner continues it), and it
/// restarts the reminders: the model, shown the steer, is reminded twice more before the
/// loop waits again, and the result, once it arrives, is still collected and answered.
#[tokio::test]
async fn a_steer_during_the_wait_is_answered_in_the_same_turn_and_restarts_the_reminders() {
    let hold = Arc::new(tokio::sync::Notify::new());
    let parent = Arc::new(UnsupervisingParent {
        hold_child: Some(hold.clone()),
        ..UnsupervisingParent::new(false)
    });
    let (h, turn) = start_unsupervising_parent(parent.clone()).await;

    // The spawn, the ignored reply and two reminders: the loop now waits for the subagent,
    // which is still running.
    await_supervision_wait(&h, &parent, 4).await;
    h.agent
        .try_queue_soft_interrupt(SUPERVISION_STEER.to_string(), None)
        .expect("a steer while the turn waits for its subagent is accepted");

    // The steer is answered, then two fresh reminders are answered, and the loop waits
    // again: the subagent is still running.
    await_supervision_wait(&h, &parent, 7).await;
    assert!(
        parent.request_words(4).contains(SUPERVISION_STEER),
        "the request after the wait carries the steer: {}",
        parent.request_words(4)
    );
    hold.notify_one();
    let messages = turn_messages(turn).await;

    assert_eq!(parent.requests(), 8, "parent requests in the turn");
    assert!(
        parent.request_words(7).contains(LONE_RESULT),
        "the request after the second wait carries the collected result"
    );
    let stored = stored_texts(&h).await;
    let reminders = stored
        .iter()
        .filter(|text| text.contains("still require supervision"))
        .count();
    assert_eq!(
        reminders, 4,
        "the steer restarts the reminders (two before it, two after): {stored:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| words(message).contains(LONE_RESULT)),
        "the result reaches the person live in this same reply"
    );
    for handle in biorouter::agents::subagent_handle::list_for_session(&h.session_id) {
        assert!(handle.latest_generation_collected());
    }
}

/// A turn whose parent parks on the reply that spends its reminders (request 3), so the
/// test can type a steer while that reply is being written. Its requests and messages.
async fn run_with_a_steer_typed_while_the_reminders_run_out(
    final_output: bool,
) -> (Harness, Arc<UnsupervisingParent>, Vec<Message>) {
    let rendezvous = ParentRendezvous::new();
    let parent = Arc::new(UnsupervisingParent {
        park_at: Some((3, rendezvous.clone())),
        ..UnsupervisingParent::new(final_output)
    });
    let (h, turn) = start_unsupervising_parent(parent.clone()).await;
    rendezvous.await_parked().await;
    h.agent
        .try_queue_soft_interrupt(SUPERVISION_STEER.to_string(), None)
        .expect("a steer while the model writes its reply is accepted");
    rendezvous.release();
    let messages = turn_messages(turn).await;
    (h, parent, messages)
}

/// The shared checks for a steer typed while the reminders run out: when the reply that
/// would spend them ends, the waiting steer restarts the count, so the model is reminded
/// (twice more) with the steer in front of it instead of the loop taking the work over.
async fn assert_a_waiting_steer_restarted_the_reminders(h: &Harness, parent: &UnsupervisingParent) {
    // Spawn, ignored reply, two reminders (requests 1 to 3); the steer restarts the
    // count: two more (requests 4 and 5); then the loop collects the result and asks once
    // more (request 6).
    assert_eq!(parent.requests(), 7, "parent requests in the turn");
    assert!(
        parent.request_words(4).contains(SUPERVISION_STEER),
        "the steer is answered in the same turn"
    );
    let stored = stored_texts(h).await;
    let reminders = stored
        .iter()
        .filter(|text| text.contains("still require supervision"))
        .count();
    assert_eq!(reminders, 4, "reminders stored: {stored:#?}");
    assert!(parent.request_words(6).contains(LONE_RESULT));
}

/// SUB: the restart where the loop decides after a text reply (the reply ends with no
/// tool call).
#[tokio::test]
async fn a_steer_typed_while_the_last_reminder_is_answered_restarts_the_count() {
    let (h, parent, _) = run_with_a_steer_typed_while_the_reminders_run_out(false).await;
    assert_a_waiting_steer_restarted_the_reminders(&h, &parent).await;
}

/// SUB: the same restart where the loop decides on a held structured final output.
#[tokio::test]
async fn a_steer_typed_while_a_held_final_output_is_written_restarts_the_count() {
    let (h, parent, messages) = run_with_a_steer_typed_while_the_reminders_run_out(true).await;
    assert_a_waiting_steer_restarted_the_reminders(&h, &parent).await;
    assert!(
        messages
            .last()
            .is_some_and(|message| message.as_concat_text().contains("done 6")),
        "the turn ends with the output written after the result was collected"
    );
}

/// SUB: Stop while the turn waits for its subagent ends the wait at once: no further
/// request is made and the reply ends, with the subagent still running (stopping it is
/// the Stop route's part, `stop_delegated_children`).
#[tokio::test]
async fn stop_during_the_wait_ends_the_turn_without_another_request() {
    let hold = Arc::new(tokio::sync::Notify::new());
    let parent = Arc::new(UnsupervisingParent {
        hold_child: Some(hold.clone()),
        ..UnsupervisingParent::new(false)
    });
    let (h, turn) = start_unsupervising_parent(parent.clone()).await;
    await_supervision_wait(&h, &parent, 4).await;
    parent.give_up.cancel();
    let messages = tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .expect("Stop ends the wait at once")
        .expect("the turn's task does not panic");
    assert_eq!(parent.requests(), 4, "no request after Stop");
    assert!(
        messages
            .iter()
            .any(|message| words(message).contains(WAITING_NOTICE)),
        "the person saw what the turn waited for before Stop"
    );
    hold.notify_one();
}
