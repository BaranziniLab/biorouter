//! SUB-NN gates: delegation to subagents, at the edges and under stress.
//!
//! Everything here drives the real agent loop through the real `subagent` tool;
//! only the provider is scripted (see `subagent_support`). The questions are the
//! ones a user asks of a delegating agent: did the child run, did its result come
//! back attached to *its own* call, does a failure surface honestly, and does
//! cancelling the parent take the children with it.
//!
//! The queue of subagents (64 running or queued) is the process's, so the tests that
//! need most of it run alone: they are `serial` and every other one `parallel` under
//! `subagent_queue`.

biorouter::sandbox_this_test_binary!();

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
                text.contains(&child_session_id),
                "spawn omitted child session {child_session_id}: {text}"
            );
            assert!(
                text.contains("end your reply") && !text.contains("workspace_watch"),
                "spawn must say how the answer comes, and that is no watch: {text}"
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
        // The parent's turn adds a result as JSON, so a summary of several lines
        // stands there with its line breaks escaped.
        let in_json = serde_json::to_string(&result.summary).unwrap();
        let collected_before_watch = parent_turn_text.contains(&in_json);
        assert!(
            watch_text.contains(&receipt.child_session_id),
            "workspace_watch omitted {}: {watch_text}",
            receipt.child_session_id
        );
        if collected_before_watch {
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
#[serial_test::parallel(subagent_queue)]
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

/// SUB: a parent that runs where nobody can be asked starts a subagent that has nobody to
/// ask either. It waited there on a card that no one would ever see.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_subagent_has_nobody_to_ask_where_its_parent_has_nobody() {
    for (watched, said) in [(true, "somebody to ask"), (false, "nobody to ask")] {
        let h = harness(vec![call("one", Call::piece("one", "asks:one"))]).await;
        let turn = drain(&h.agent, &h.session_id);
        let turn = match watched {
            true => turn.await,
            false => biorouter::user_surface::without_human_surface(turn).await,
        };
        turn.expect("turn completes");
        let answer = child_named(&h, "one")
            .result()
            .expect("it answered")
            .summary;
        assert_eq!(answer, format!("child one has {said}"));
    }
}

/// The side panel's source of truth, end to end: once a batch has finished, the
/// roster lists every child with the status its run ended in, each child's row
/// carries its durable spawn and outcome records (so the status survives a
/// daemon restart, when the in-memory handle is gone), and nothing was written
/// onto the PARENT's row.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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
                // of turns. The loop's own stop notice is an ordinary assistant text message,
                // and it must not be read as the child's finished answer.
                let mute = &collected["mute"];
                assert_eq!(mute.status, "incomplete", "SUB-03: {}", mute.summary);
                assert!(
                    mute.summary.starts_with("Stopped by a limit (turn_limit)")
                        && !mute.summary.contains("action limit for this turn"),
                    "SUB-03: the parent learns which limit stopped it: {}",
                    mute.summary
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
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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
#[serial_test::parallel(subagent_queue)]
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

/// How many parent requests an [`EndingParent`] answers before it gives up on the turn.
/// Far above what any test here makes, so reaching it means the turn has no end.
const GIVE_UP_AFTER: usize = 40;

/// A parent that starts its subagents and then only ends its replies: with the text
/// "Done.", or, when `final_output` is set, with a call to the workflow's final-output
/// tool. It never watches or reads, so what it knows is what the loop adds. Past
/// [`GIVE_UP_AFTER`] requests it trips `give_up`, so a turn without an end fails with a
/// count rather than a hang.
struct EndingParent {
    inner: Arc<ScriptedSubagentProvider>,
    /// The calls each parent request makes (0 is the first). Any other request ends the
    /// reply.
    batches: HashMap<usize, Vec<(String, Call)>>,
    parent_calls: AtomicUsize,
    give_up: CancellationToken,
    final_output: bool,
    /// The words of every message each parent request was sent, one entry per request.
    seen: std::sync::Mutex<Vec<String>>,
    /// When set, parent request number `.0` parks on `.1` before it answers.
    park_at: Option<(usize, Arc<ParentRendezvous>)>,
    context_limit: Option<usize>,
    /// Stand in for a coding agent: make the calls over the tool bridge, inside the
    /// request, and then end the reply.
    bridged: bool,
    /// The parent requests answered with a call written as text, which runs nothing.
    written: std::ops::Range<usize>,
}

impl EndingParent {
    fn new(batch: Vec<(String, Call)>) -> Self {
        Self {
            inner: Arc::new(ScriptedSubagentProvider::new(Vec::new())),
            batches: HashMap::from([(0, batch)]),
            parent_calls: AtomicUsize::new(0),
            give_up: CancellationToken::new(),
            final_output: false,
            seen: std::sync::Mutex::new(Vec::new()),
            park_at: None,
            context_limit: None,
            bridged: false,
            written: 0..0,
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

    /// Let `count` more children scripted `held` answer.
    fn release(&self, count: usize) {
        self.inner.ledger.gate.add_permits(count);
    }

    async fn call_over_the_bridge(&self, batch: &[(String, Call)]) {
        use biorouter::providers::coding_agent::bridge;
        let url = bridge::active_bridge_url().expect("the loop offers the bridge");
        let nonce = url.rsplit('/').next().expect("the URL ends in its nonce");
        let grant = bridge::lookup(nonce).expect("the grant is live");
        for (id, call) in batch {
            let Call::Spawn(arguments) = call else {
                panic!("{id} is no spawn");
            };
            let started = grant
                .call(rmcp::model::CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "workspace__subagent".into(),
                    arguments: arguments.as_object().cloned(),
                })
                .await
                .unwrap_or_else(|error| panic!("{id} did not start: {error}"));
            assert!(result_text(&started).contains("end your reply"));
        }
    }
}

#[async_trait]
impl Provider for EndingParent {
    async fn complete(
        &self,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        if system_prompt.contains("You are a specialized subagent") {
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
        if call + 1 >= GIVE_UP_AFTER {
            self.give_up.cancel();
        }
        let reply = match self.batches.get(&call) {
            _ if self.written.contains(&call) => Message::assistant().with_text(format!(
                "Step {call}: one subagent checks it.\n\n[called tool: workspace__subagent, \
                 Args: {{\"role\": \"check\"}}]"
            )),
            Some(batch) if self.bridged => {
                self.call_over_the_bridge(batch).await;
                Message::assistant().with_text("Started.")
            }
            Some(batch) => ScriptedSubagentProvider::calls(batch),
            // A different answer each time, so no repeat guard ends the turn first.
            None if self.final_output => Message::assistant().with_tool_request(
                format!("final-{call}"),
                Ok(rmcp::model::CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "workflow__final_output".into(),
                    arguments: Some(rmcp::object!({ "answer": format!("done {call}") })),
                }),
            ),
            None => Message::assistant().with_text("Done."),
        };
        Ok((reply, ScriptedSubagentProvider::usage()))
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
        self.inner
            .get_model_config()
            .with_context_limit(self.context_limit)
    }

    fn metadata() -> ProviderMetadata {
        ScriptedSubagentProvider::metadata()
    }

    fn get_name(&self) -> &str {
        if self.bridged {
            "claude_code"
        } else {
            "ending-parent"
        }
    }

    fn uses_tool_bridge(&self) -> bool {
        self.bridged
    }
}

/// One turn of a chat, in its own task: every message it yields. `stop` is its Stop.
fn start_turn(
    h: &Harness,
    ask: &str,
    stop: CancellationToken,
) -> tokio::task::JoinHandle<Vec<Message>> {
    let agent = h.agent.clone();
    let session_id = h.session_id.clone();
    let ask = Message::user().with_text(ask);
    tokio::spawn(async move {
        use futures::StreamExt;
        let stream = agent
            .reply(
                ask,
                biorouter::agents::SessionConfig {
                    id: session_id,
                    schedule_id: None,
                    max_turns: Some(200),
                    max_tool_calls: None,
                    budget: None,
                    retry_config: None,
                    reasoning_effort: None,
                },
                Some(stop),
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
    })
}

/// Start the first turn of `parent`.
async fn start_parent(
    parent: Arc<EndingParent>,
) -> (Harness, tokio::task::JoinHandle<Vec<Message>>) {
    let h = harness(Vec::new()).await;
    h.agent
        .update_provider(parent.clone(), &h.session_id)
        .await
        .expect("the parent binds");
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
    let turn = start_turn(&h, "delegate the work", parent.give_up.clone());
    (h, turn)
}

/// Every message a started turn yielded, once it ends.
async fn turn_messages(turn: tokio::task::JoinHandle<Vec<Message>>) -> Vec<Message> {
    tokio::time::timeout(Duration::from_secs(120), turn)
        .await
        .expect("the turn ends")
        .expect("the turn's task does not panic")
}

/// One whole turn of `parent`.
async fn run_parent(parent: EndingParent) -> (Harness, Arc<EndingParent>, Vec<Message>) {
    let parent = Arc::new(parent);
    let (h, turn) = start_parent(parent.clone()).await;
    let messages = turn_messages(turn).await;
    assert!(
        !parent.give_up.is_cancelled(),
        "the turn has no end: {} requests",
        parent.requests()
    );
    (h, parent, messages)
}

/// Wait until the turn waits for its subagents with `requests` parent requests made and
/// `added` answers in the chat. A liveness bound, never what orders the test.
async fn await_supervision_wait(h: &Harness, parent: &EndingParent, requests: usize, added: usize) {
    let in_the_chat = || async { answers_in(&stored_texts(h).await.join("\n")) };
    tokio::time::timeout(Duration::from_secs(60), async {
        while !(parent.requests() == requests
            && h.agent.loop_phase_snapshot().0
                == biorouter::agents::loop_phase::LoopPhase::SupervisionWait
            && in_the_chat().await == added)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the turn waits after {requests} requests with {added} answers added (made {}, \
             phase {:?})",
            parent.requests(),
            h.agent.loop_phase_snapshot().0
        )
    });
}

/// The subagent this chat started under `title`.
fn child_named(
    h: &Harness,
    title: &str,
) -> Arc<biorouter::agents::subagent_handle::BackgroundSubagent> {
    biorouter::agents::subagent_handle::list_for_session(&h.session_id)
        .into_iter()
        .find(|child| child.title == title)
        .unwrap_or_else(|| panic!("no subagent {title}"))
}

/// How many answers of subagents the loop added to `words`.
fn answers_in(words: &str) -> usize {
    words.matches("reached a terminal result").count()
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

/// The stored counts of subagents, in order.
async fn stored_counts(h: &Harness) -> Vec<String> {
    let counts = |text: &String| {
        text.split_once(" subagent")
            .is_some_and(|(total, rest)| total.parse::<usize>().is_ok() && rest.contains(": "))
    };
    stored_texts(h).await.into_iter().filter(counts).collect()
}

/// A word no other answer holds.
fn a_word() -> String {
    format!("w{}", uuid::Uuid::new_v4().simple())
}

/// The words the subagent's result carries once the parent's chat holds it.
const LONE_RESULT: &str = "child lone done";
/// What the person is told while the turn waits for its one subagent.
const WAITING_NOTICE: &str = "Waiting for 1 subagent this chat started";

fn one_lone_child() -> Vec<(String, Call)> {
    vec![call("lone", Call::piece("lone", "ok:lone"))]
}

/// The shared checks of a parent that only ends its replies: three requests (the spawn,
/// the reply that ends with the subagent out, and the one that reads its answer), the
/// answer and its count in the chat, and the person told what the turn waited for.
async fn assert_the_answer_came_to_the_parent(
    h: &Harness,
    parent: &EndingParent,
    messages: &[Message],
) {
    assert_eq!(parent.requests(), 3, "parent requests in the turn");
    for index in 0..2 {
        assert!(
            !parent.request_words(index).contains(LONE_RESULT),
            "request {index} is sent before the result is collected"
        );
    }
    let last = parent.request_words(2);
    assert!(last.contains(LONE_RESULT), "{last}");
    assert_eq!(
        stored_counts(h).await,
        [
            "1 subagent: 1 answered (lone). Go on with the user's task: a piece an answer \
             left undone, the next stage, or your final answer. No subagent is running now, \
             so a reply that starts none ends your work."
        ]
    );
    assert!(last.contains("1 subagent: 1 answered (lone)."), "{last}");
    assert!(
        stored_texts(h)
            .await
            .iter()
            .any(|text| text.contains(WAITING_NOTICE)),
        "the person is told what the turn waits for"
    );
    assert!(
        messages
            .iter()
            .any(|message| words(message).contains(WAITING_NOTICE)),
        "and sees it live"
    );
    for handle in biorouter::agents::subagent_handle::list_for_session(&h.session_id) {
        assert!(handle.latest_generation_collected());
    }
}

/// SUB: ending the reply is how a parent collects. The turn waits, adds the answer, and
/// asks the model once more with the answer in front of it. No reminder is sent: a model
/// that kept answering "Done." once cost 1,758 requests in 180 seconds, then five, now
/// three.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_parent_that_only_ends_its_reply_gets_the_answer_in_three_requests() {
    let (h, parent, messages) = run_parent(EndingParent::new(one_lone_child())).await;
    assert_the_answer_came_to_the_parent(&h, &parent, &messages).await;
}

/// SUB: a parent that wrote its call as text is told once that nothing ran, and makes it. One
/// that does it again right away ends its turn, as any reply without a call does.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_call_written_as_text_is_asked_for_once() {
    let mut parent = EndingParent::new(Vec::new());
    parent.batches = HashMap::from([(1, one_lone_child())]);
    parent.written = 0..1;
    let (_, parent, _) = run_parent(parent).await;
    assert_eq!(parent.requests(), 4, "written, made, ended, answered");
    assert!(!parent.request_words(0).contains("Nothing ran"));
    assert!(parent
        .request_words(1)
        .contains("Nothing ran: your reply ended on a tool call written as text"));
    assert!(parent.request_words(3).contains("1 subagent: 1 answered"));

    // While a subagent is out, the note goes with its answer.
    let mut busy = EndingParent::new(one_lone_child());
    busy.written = 1..2;
    let (_, busy, _) = run_parent(busy).await;
    assert_eq!(busy.requests(), 3, "started, written, answered");
    let last = busy.request_words(2);
    assert!(last.contains("Nothing ran: ") && last.contains("1 subagent: 1 answered"));

    let mut stubborn = EndingParent::new(Vec::new());
    stubborn.batches.clear();
    stubborn.written = 0..GIVE_UP_AFTER;
    let (_, stubborn, _) = run_parent(stubborn).await;
    assert_eq!(stubborn.requests(), 2);
}

/// SUB: the same when the parent offers a structured final output instead of text: the
/// output is held back while a subagent is out, and the one the model writes with the
/// answer in front of it is the turn's answer, so a scheduled or command-line run still
/// ends with its structured output.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_structured_final_output_waits_for_the_subagent_and_is_written_again() {
    let (h, parent, messages) = run_parent(EndingParent {
        final_output: true,
        ..EndingParent::new(one_lone_child())
    })
    .await;
    assert_the_answer_came_to_the_parent(&h, &parent, &messages).await;
    let shown = |answer: &str| {
        messages
            .iter()
            .any(|message| message.as_concat_text().contains(answer))
    };
    assert!(
        messages
            .last()
            .is_some_and(|message| message.as_concat_text().contains("done 2")),
        "the turn ends with the output written after the answer came: {:#?}",
        messages.iter().map(words).collect::<Vec<_>>()
    );
    assert!(!shown("done 1"), "the output written before it never shows");
}

/// SUB: a whole stage. Twelve subagents, of which one is stopped by its limit, one fails
/// and one answers in 40,000 characters. Every answer is in the parent's next request, or
/// in the reply to the call the shortened one prints, and the count names all twelve by
/// the role the parent gave them. No word of an answer is in the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::parallel(subagent_queue)]
async fn a_stage_of_twelve_loses_no_answer_and_counts_what_is_missing() {
    const LIMITED: usize = 7;
    const FAILING: usize = 11;
    const LONG: usize = 4;
    let titles: Vec<String> = (1..=12).map(|n| format!("paper {n:02}")).collect();
    let found: Vec<String> = titles.iter().map(|_| a_word()).collect();
    let batch = (1..=12)
        .map(|n| {
            let script = match n {
                LIMITED => format!("silent:p{n}"),
                FAILING => format!("fail:p{n}"),
                LONG => format!("tells:p{n}:40000:{}", found[n - 1]),
                _ => format!("tells:p{n}:900:{}", found[n - 1]),
            };
            call(&format!("call-{n}"), Call::piece(&titles[n - 1], &script))
        })
        .collect();
    let (h, parent, _) = run_parent(EndingParent::new(batch)).await;

    assert_eq!(parent.requests(), 3);
    let request = parent.request_words(2);
    assert_eq!(answers_in(&request), 12);
    for n in 1..=12 {
        let whole = request.contains(&found[n - 1]);
        assert_eq!(whole, ![LIMITED, FAILING, LONG].contains(&n), "paper {n}");
    }

    let counts = stored_counts(&h).await;
    assert_eq!(counts.len(), 1, "{counts:#?}");
    let count = &counts[0];
    assert!(count.starts_with("12 subagents: 10 answered ("), "{count}");
    assert!(
        count.ends_with(
            "), 1 incomplete (paper 07), 1 error (paper 11). Start each unfinished one \
             again. Make it smaller if a limit stopped it. Skip it if another has done \
             its piece. An answer marked Shortened is whole in its own chat: make the call in \
             it only if you need the part that was cut. Go on with the user's task: a piece an \
             answer left undone, the next stage, or your final answer. No subagent is running \
             now, so a reply that starts none ends your work."
        ),
        "{count}"
    );
    for title in &titles {
        assert_eq!(count.matches(title.as_str()).count(), 1, "{title}: {count}");
    }
    assert!(!count.contains("child p") && found.iter().all(|word| !count.contains(word)));

    // The shortened answer prints the call that returns it whole.
    let printed = request
        .split("workspace_read_conversation ")
        .find_map(|rest| rest.split_once("}]"))
        .map(|(arguments, _)| format!("{arguments}}}").replace("\\\"", "\""))
        .expect("the shortened answer prints a call");
    let workspace = WorkspaceClient::new(PlatformExtensionContext {
        extension_manager: None,
        session_manager: h.agent.config.session_manager.clone(),
    })
    .expect("workspace collector starts");
    let arguments = serde_json::from_str(&printed).expect("its arguments are JSON");
    let whole = workspace_call(
        &workspace,
        &h.session_id,
        "workspace_read_conversation",
        arguments,
    )
    .await;
    assert!(result_text(&whole).contains(&found[LONG - 1]));
}

/// The steer the tests below type while the turn is busy.
const STAGE_STEER: &str = "summarise what you have so far";

/// SUB: a steer typed while five of twelve have answered ends the wait and is answered in
/// the same turn, after a count of five and seven. The turn then waits for the seven.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(subagent_queue)]
async fn a_steer_during_the_wait_is_answered_and_the_rest_still_come() {
    let batch = (1..=12)
        .map(|n| {
            let kind = if n <= 5 { "ok" } else { "held" };
            let piece = Call::piece(&format!("part {n:02}"), &format!("{kind}:p{n}"));
            call(&format!("call-{n}"), piece)
        })
        .collect();
    let parent = Arc::new(EndingParent::new(batch));
    let (h, turn) = start_parent(parent.clone()).await;
    await_supervision_wait(&h, &parent, 2, 5).await;
    h.agent
        .try_queue_soft_interrupt(STAGE_STEER.to_string(), None)
        .expect("a steer while the turn waits for its subagents is accepted");
    await_supervision_wait(&h, &parent, 3, 5).await;

    let request = parent.request_words(2);
    let count = request.find("12 subagents: 5 answered (").expect("a count");
    let steer = request.find(STAGE_STEER).expect("the steer");
    assert!(count < steer, "the person's words stay last: {request}");
    assert!(request.contains("), 7 still running. The rest are added when you end your reply."));

    parent.release(7);
    turn_messages(turn).await;
    assert_eq!(parent.requests(), 4);
    assert_eq!(answers_in(&parent.request_words(3)), 12);
    let counts = stored_counts(&h).await;
    assert_eq!(counts.len(), 2, "{counts:#?}");
    assert!(counts[1].starts_with("7 subagents: 7 answered ("));
    assert!(counts[1].ends_with(
        "). Go on with the user's task: a piece an answer left undone, the next stage, or \
         your final answer. No subagent is running now, so a reply that starts none ends your \
         work."
    ));
}

/// SUB: a steer typed while the model writes the reply that ends with its subagent out is
/// answered in the same turn, and the subagent's answer still comes.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_steer_typed_while_the_reply_is_written_is_answered_and_the_answer_still_comes() {
    for final_output in [false, true] {
        let rendezvous = ParentRendezvous::new();
        let parent = Arc::new(EndingParent {
            final_output,
            park_at: Some((1, rendezvous.clone())),
            ..EndingParent::new(one_lone_child())
        });
        let (h, turn) = start_parent(parent.clone()).await;
        rendezvous.await_parked().await;
        h.agent
            .try_queue_soft_interrupt(STAGE_STEER.to_string(), None)
            .expect("a steer while the model writes its reply is accepted");
        rendezvous.release();
        turn_messages(turn).await;

        let last = parent.request_words(parent.requests() - 1);
        assert!(last.contains(STAGE_STEER) && last.contains(LONE_RESULT));
        assert!(parent.requests() <= 4, "{} requests", parent.requests());
        assert_eq!(answers_in(&stored_texts(&h).await.join("\n")), 1);
    }
}

/// SUB: Stop while the turn waits ends the wait at once, with no further request and no
/// count, and the person's Stop ends the subagents. Once they have ended, the next
/// question is answered without them: nothing they left is added or counted, and the
/// model is told after the person's words, once, that they were stopped.
#[tokio::test]
#[serial_test::serial(subagent_queue)]
async fn stop_during_the_wait_ends_the_subagents_and_adds_nothing_later() {
    let batch = (1..=3)
        .map(|n| {
            call(
                &format!("call-{n}"),
                Call::piece(&format!("part {n}"), &format!("held:p{n}")),
            )
        })
        .collect();
    let parent = Arc::new(EndingParent::new(batch));
    let (h, turn) = start_parent(parent.clone()).await;
    await_supervision_wait(&h, &parent, 2, 0).await;
    parent.give_up.cancel();
    let stopped = biorouter::agents::subagent_handle::stop_delegated_children(
        &h.session_id,
        biorouter::agents::subagent_handle::ChildStopCause::ParentStopped,
    );
    assert_eq!(stopped.len(), 3, "the Stop reaches every subagent");
    tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .expect("Stop ends the wait at once")
        .expect("the turn's task does not panic");
    assert_eq!(parent.requests(), 2, "no request after Stop");

    let children = biorouter::agents::subagent_handle::list_for_session(&h.session_id);
    for child in &children {
        child
            .wait(Duration::from_secs(30))
            .await
            .expect("the stopped subagent ends");
    }
    let told = "3 subagents were stopped before this message (part ";
    for (question, requests) in [("continue", 3), ("what is the time?", 4)] {
        turn_messages(start_turn(&h, question, CancellationToken::new())).await;
        assert_eq!(parent.requests(), requests, "one request answers it");
        let request = parent.request_words(requests - 1);
        assert_eq!(answers_in(&request), 0);
        assert_eq!(request.matches(told).count(), 1, "{request}");
        assert!(request.find("continue") < request.find(told), "{request}");
    }
    let stored = stored_texts(&h).await.join("\n");
    assert_eq!(answers_in(&stored), 0, "{stored}");
    assert_eq!(stored_counts(&h).await, [""; 0]);
}

/// SUB: the person stops one of two subagents. The count says it was stopped, and does
/// not ask the model to start it again.
#[tokio::test]
#[serial_test::serial(subagent_queue)]
async fn a_subagent_stopped_by_itself_is_counted_as_stopped() {
    let pieces = ["kept", "ended"];
    let batch = pieces.map(|name| call(name, Call::piece(name, &format!("held:{name}"))));
    let parent = Arc::new(EndingParent::new(batch.to_vec()));
    let (h, turn) = start_parent(parent.clone()).await;
    await_supervision_wait(&h, &parent, 2, 0).await;
    let child = child_named(&h, "ended");
    let detail = format!("child session {}", child.child_session_id);
    let work = biorouter_mcp::active_work::active_work();
    let stop = async {
        loop {
            let running = work.list().into_iter();
            let mut its = running.filter(|item| item.detail.as_ref() == Some(&detail));
            if let Some(item) = its.next() {
                break assert!(work.cancel(&item.id));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), stop)
        .await
        .expect("the subagent runs");
    child
        .wait(Duration::from_secs(30))
        .await
        .expect("the stopped subagent ends");
    parent.release(1);
    turn_messages(turn).await;
    assert_eq!(
        stored_counts(&h).await,
        [
            "2 subagents: 1 answered (kept), 1 stopped (ended). Leave a stopped one, unless \
             the user asks for it. Go on with the user's task: a piece an answer left undone, \
             the next stage, or your final answer. No subagent is running now, so a reply \
             that starts none ends your work."
        ]
    );
}

/// SUB: a call in the turn took a subagent's failure before the reply ended. There is
/// nothing to wait for, and the model is still told what is missing before it may end.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn a_failure_read_during_the_turn_is_counted_before_it_ends() {
    let rendezvous = ParentRendezvous::new();
    let parent = Arc::new(EndingParent {
        park_at: Some((1, rendezvous.clone())),
        ..EndingParent::new(vec![call("lone", Call::piece("lone", "fail:lone"))])
    });
    let (h, turn) = start_parent(parent.clone()).await;
    rendezvous.await_parked().await;
    let child = child_named(&h, "lone");
    let workspace = WorkspaceClient::new(PlatformExtensionContext {
        extension_manager: None,
        session_manager: h.agent.config.session_manager.clone(),
    })
    .expect("workspace collector starts");
    let arguments = serde_json::json!({
        "session_ids": [child.child_session_id],
        "mode": "all",
        "timeout_s": 60
    });
    workspace_call(&workspace, &h.session_id, "workspace_watch", arguments).await;
    assert!(child.latest_generation_collected(), "the watch took it");
    rendezvous.release();
    turn_messages(turn).await;

    assert_eq!(parent.requests(), 3, "one more request reads the count");
    assert_eq!(answers_in(&parent.request_words(2)), 0);
    let counts = stored_counts(&h).await;
    assert_eq!(counts.len(), 1, "{counts:#?}");
    assert!(
        counts[0].starts_with("1 subagent: 1 error (lone). Start each unfinished one again"),
        "{counts:#?}"
    );
    assert!(parent.request_words(2).contains(&counts[0]));
}

/// SUB: a stage may start with one brief for every piece. Twenty-four calls that differ
/// in one character of a role are no loop: none is warned about or stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(subagent_queue)]
async fn one_brief_for_many_pieces_is_no_loop() {
    let batch = (0..24)
        .map(|n| {
            let letter = char::from(b'a' + n);
            let role = format!("reader of the long review no {letter}");
            assert_eq!(role.chars().count(), 30);
            call(&format!("call-{n}"), Call::piece(&role, "ok:same"))
        })
        .collect();
    let (h, parent, messages) = run_parent(EndingParent::new(batch)).await;
    for (id, text, is_error) in tool_responses(&messages) {
        assert!(!is_error, "{id}: {text}");
    }
    assert_eq!(parent.requests(), 3);
    for index in 0..3 {
        assert!(!parent.request_words(index).contains("Possible loop"));
    }
    let counts = stored_counts(&h).await;
    assert!(
        counts[0].starts_with("24 subagents: 24 answered ("),
        "{counts:#?}"
    );
}

/// SUB: seventy pieces at once. Sixty-four start, six are refused because the queue is
/// full, and after the wait the same six start: a full queue never blocks the tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(subagent_queue)]
async fn pieces_a_full_queue_refused_start_after_the_wait() {
    let pieces = |range: std::ops::Range<usize>, when: &str| -> Vec<(String, Call)> {
        let piece = |n| {
            let piece = Call::piece(&format!("piece {n:02}"), &format!("held:p{n}"));
            call(&format!("{when}-{n}"), piece)
        };
        range.map(piece).collect()
    };
    let mut parent = EndingParent::new(pieces(0..70, "first"));
    parent.batches.insert(2, pieces(64..70, "again"));
    parent.release(70);
    let (h, parent, messages) = run_parent(parent).await;

    let refused: Vec<_> = tool_responses(&messages)
        .into_iter()
        .filter(|(_, _, is_error)| *is_error)
        .collect();
    assert_eq!(refused.len(), 6, "{refused:#?}");
    for (id, text, _) in &refused {
        assert!(id.starts_with("first-") && text.contains("64"), "{text}");
    }
    assert_eq!(parent.requests(), 5);
    let told = parent.request_words(1);
    assert!(!told.contains("in a row have now failed"), "{told}");
    let counts = stored_counts(&h).await;
    assert_eq!(counts.len(), 2, "{counts:#?}");
    assert!(counts[0].starts_with("64 subagents: 64 answered ("));
    assert!(counts[1].starts_with("6 subagents: 6 answered ("));
}

/// SUB: a window that can hold half of a stage. The answers are shortened to fit
/// together, so the next request reads all twelve, and nothing sums the chat up before it
/// does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::parallel(subagent_queue)]
async fn a_stage_larger_than_the_window_is_shortened_and_read_before_any_compaction() {
    let batch = (1..=12)
        .map(|n| {
            let script = format!("table:p{n}:14000:{}", a_word());
            call(
                &format!("call-{n}"),
                Call::piece(&format!("table {n:02}"), &script),
            )
        })
        .collect();
    let (h, parent, _) = run_parent(EndingParent {
        context_limit: Some(70_000),
        ..EndingParent::new(batch)
    })
    .await;
    assert_eq!(
        parent.requests(),
        3,
        "a request to sum the chat up would be a fourth"
    );
    let request = parent.request_words(2);
    assert_eq!(answers_in(&request), 12);
    assert_eq!(request.matches("[Shortened. The whole answer").count(), 12);
    let count = &stored_counts(&h).await[0];
    assert!(count.contains("make the call in it only if you need the part that was cut."));
}

/// SUB: the effort a spawn names is the child's, not the chat's: twice the steps.
#[tokio::test]
#[serial_test::parallel(subagent_queue)]
async fn the_effort_a_spawn_names_is_the_childs() {
    let deep = serde_json::json!({
        "role": "deep",
        "instructions": "Do your piece. TASK:silent:deep",
        "settings": { "effort": "deep" },
    });
    let (h, _, _) = run_parent(EndingParent::new(vec![
        call("plain", Call::piece("plain", "silent:plain")),
        call("deep", Call::Spawn(deep)),
    ]))
    .await;
    let steps_of = |title: &str| child_named(&h, title).result().expect("a result").summary;
    assert!(
        steps_of("plain").contains("after 3 actions"),
        "{}",
        steps_of("plain")
    );
    assert!(
        steps_of("deep").contains("after 6 actions"),
        "{}",
        steps_of("deep")
    );
}

/// SUB: a coding agent starts a stage over the tool bridge. Each call returns at once and
/// its own turn ends while the subagents work, so the loop, not an open call, waits for
/// them; the next request reads the answers.
#[tokio::test]
#[serial_test::serial(subagent_queue)]
async fn a_coding_agents_stage_leaves_no_call_open() {
    use biorouter::providers::coding_agent::bridge;
    bridge::publish_base_url("http://127.0.0.1:65535");
    let batch = vec![
        call("one", Call::piece("one", "held:one")),
        call("two", Call::piece("two", "held:two")),
    ];
    let parent = Arc::new(EndingParent {
        bridged: true,
        ..EndingParent::new(batch)
    });
    let (h, turn) = start_parent(parent.clone()).await;
    await_supervision_wait(&h, &parent, 1, 0).await;
    assert_eq!(bridge::live_grants(), 0, "no call can be open");
    parent.release(2);
    turn_messages(turn).await;
    assert_eq!(parent.requests(), 2);
    let request = parent.request_words(1);
    assert!(request.contains("child one done") && request.contains("child two done"));
    assert!(stored_counts(&h).await[0].starts_with("2 subagents: 2 answered ("));
}
