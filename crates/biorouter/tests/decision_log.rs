//! The decision log end to end: the decision service writing through the
//! production sink into a real session store, read back by every reader a
//! surface uses, then gone with the chat. Offline: the model is an in-process
//! fake, or the real System One adapter against wiremock on loopback, and
//! nothing reaches a network.
//!
//! The migration test opens a store the way an older build leaves it (schema
//! 20, no `decisions` table, chats and messages on disk) with raw SQL, then
//! lets `SessionManager` upgrade it.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use biorouter::conversation::message::Message;
use biorouter::decision::log::{
    count_for_sessions, get, list, summary, DecisionQuery, SqliteDecisionSink,
};
use biorouter::decision::types::{
    DecisionAdapter, DecisionKindTag, ModelVerdicts, ProbabilitySource, QuestionVerdict,
};
use biorouter::decision::{
    settle_late_answers, DecisionCaps, DecisionChunk, DecisionContext, DecisionError, DecisionKind,
    DecisionLogEntry, DecisionModel, DecisionModelEntry, DecisionModelRef, DecisionModelSource,
    DecisionOrigin, DecisionOutcome, DecisionRequest, DecisionResult, DecisionService,
    DecisionSession, DecisionSink, DecisionUsage, DecisionUseGate, Question, Threshold,
};
use biorouter::privacy::affiliation::ModelAffiliation;
use biorouter::privacy::{ProviderTier, SessionClassification};
use biorouter::providers::decision::catalog::baseten_entry;
use biorouter::providers::decision::SystemOneAdapter;
use biorouter::session::{SessionManager, SessionType};
use indexmap::IndexMap;
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[ctor::ctor]
fn sandbox() {
    if biorouter::config::paths::Paths::path_root_override().is_some() {
        return;
    }
    let root = tempfile::TempDir::new().expect("a sandbox");
    std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
    std::env::set_var("BIOROUTER_DISABLE_KEYRING", "true");
    static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let _ = ROOT.set(root);
}

const MODEL: &str = "tev1:0.8b";

/// A local yes/no checker that says "yes" to any chunk mentioning MS, and
/// fails any chunk that says `FAIL`, so a batch has passes, fails and errors.
struct FakeChecker {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl DecisionModel for FakeChecker {
    fn model_ref(&self) -> DecisionModelRef {
        DecisionModelRef::new("ollama_decision", MODEL).with_adapter(DecisionAdapter::SystemOne)
    }
    fn display_name(&self) -> String {
        MODEL.to_string()
    }
    fn tier(&self) -> ProviderTier {
        ProviderTier::Private
    }
    fn affiliation(&self) -> Option<ModelAffiliation> {
        None
    }
    fn caps(&self) -> DecisionCaps {
        DecisionCaps {
            max_images: 0,
            kinds: vec![DecisionKindTag::Binary],
            max_questions: 64,
            context_tokens: 8_192,
            max_concurrency: 4,
            max_request_bytes: None,
            local: true,
        }
    }
    async fn decide(&self, request: &DecisionRequest) -> DecisionResult<ModelVerdicts> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = request.context.render_text();
        if text.contains("FAIL") {
            return Err(biorouter::decision::DecisionError::Invalid(
                "the model could not read this note".to_string(),
            ));
        }
        let p_yes = if text.contains("MS") { 0.96 } else { 0.08 };
        let verdicts = request
            .questions
            .keys()
            .map(|name| QuestionVerdict {
                question: name.clone(),
                probabilities: IndexMap::from([
                    ("yes".to_string(), p_yes),
                    ("no".to_string(), 1.0 - p_yes),
                ]),
                source: ProbabilitySource::Native,
                calibrated: true,
                reported_choice: None,
                raw: json!({"noul": p_yes}),
            })
            .collect();
        Ok(ModelVerdicts {
            verdicts,
            usage: Default::default(),
            served_model: Some(MODEL.to_string()),
        })
    }
}

struct OneModel {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl DecisionModelSource for OneModel {
    async fn list(&self) -> Vec<DecisionModelEntry> {
        vec![DecisionModelEntry {
            provider: "ollama_decision".to_string(),
            model: MODEL.to_string(),
            display_name: MODEL.to_string(),
            context_tokens: 8_192,
            kinds: vec![DecisionKindTag::Binary],
            tier: ProviderTier::Private,
            affiliation: None,
            adapter: DecisionAdapter::SystemOne,
            local: true,
            load_refusal: None,
        }]
    }
    async fn open(&self, _: &DecisionModelRef) -> DecisionResult<Arc<dyn DecisionModel>> {
        Ok(Arc::new(FakeChecker {
            calls: Arc::clone(&self.calls),
        }))
    }
}

/// No workspace in this test fences the chat.
struct NoCrew;

#[async_trait]
impl DecisionUseGate for NoCrew {
    async fn check(&self, _: &DecisionSession, _: &dyn DecisionModel) -> DecisionResult<()> {
        Ok(())
    }
}

fn has_ms() -> IndexMap<String, Question> {
    IndexMap::from([(
        "has_ms".to_string(),
        Question {
            instructions: "Does this note state the patient has multiple sclerosis?".into(),
            kind: DecisionKind::Binary {},
            threshold: Some(Threshold::Yes(0.9)),
        },
    )])
}

async fn chat(manager: &SessionManager, dir: &tempfile::TempDir) -> String {
    let id = manager
        .create_session(
            dir.path().into(),
            "Synthetic notes".into(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    manager
        .add_message(&id, &Message::user().with_text("Find the MS patients."))
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn a_batch_is_one_row_per_chunk_and_every_reader_aggregates_it() {
    let dir = tempfile::TempDir::new().unwrap();
    let manager = Arc::new(SessionManager::new(dir.path().into()));
    let id = chat(&manager, &dir).await;
    let quiet = chat(&manager, &dir).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let service = DecisionService::new(Arc::new(OneModel {
        calls: Arc::clone(&calls),
    }))
    .with_default_model(None)
    .with_use_gate(Arc::new(NoCrew))
    .with_sink(Arc::new(SqliteDecisionSink {
        session_manager: Arc::clone(&manager),
    }));

    let session = DecisionSession::new(&id, SessionClassification::Private, true)
        .with_origin(DecisionOrigin::Tool, Some("call_1".to_string()))
        .with_turn(Some("turn-1".to_string()))
        .with_origin_label(Some("decide".to_string()));
    let chunks: Vec<DecisionChunk> = (0..30)
        .map(|i| DecisionChunk {
            id: format!("note-{i:04}"),
            context: DecisionContext::Text(match i % 10 {
                0 => format!("SYNTHETIC NOTE {i}: FAIL"),
                1..=3 => format!("SYNTHETIC NOTE {i}: RRMS since 2019, MS clinic follow-up."),
                _ => format!("SYNTHETIC NOTE {i}: migraine, no demyelination."),
            }),
        })
        .collect();
    let outcomes = service
        .decide_batch(Some(&session), None, &has_ms(), chunks, "batch-1")
        .await
        .unwrap();
    assert_eq!(outcomes.len(), 30);

    // A monitor in the same turn.
    let monitor = DecisionSession::new(&id, SessionClassification::Private, true)
        .with_origin(DecisionOrigin::Monitor, Some("form-reached".to_string()))
        .with_turn(Some("turn-1".to_string()))
        .with_origin_label(Some("Form reached".to_string()));
    service
        .decide(
            Some(&monitor),
            None,
            &DecisionRequest {
                images: Vec::new(),
                questions: has_ms(),
                context: DecisionContext::Text("the agent is on the login page".into()),
            },
        )
        .await
        .unwrap();

    let batch = list(
        &manager,
        &id,
        &DecisionQuery {
            batch_id: Some("batch-1".to_string()),
            limit: Some(200),
            ..DecisionQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(batch.total, 30, "one row per chunk");
    assert_eq!(batch.records.len(), 30);
    let mut chunk_ids: Vec<_> = batch
        .records
        .iter()
        .map(|r| r.chunk_id.clone().unwrap())
        .collect();
    chunk_ids.sort();
    chunk_ids.dedup();
    assert_eq!(chunk_ids.len(), 30);
    let errors = batch
        .records
        .iter()
        .filter(|r| r.outcome == DecisionOutcome::Error)
        .count();
    assert_eq!(errors, 3);
    let failed_row = batch
        .records
        .iter()
        .find(|r| r.outcome == DecisionOutcome::Error)
        .unwrap();
    assert!(failed_row
        .error
        .as_deref()
        .unwrap()
        .contains("could not read"));
    assert!(failed_row.decisions.is_empty());

    let detail = get(&manager, &id, &batch.records[0].id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(detail.context, DecisionContext::Text(ref t) if t.starts_with("SYNTHETIC")));

    let summary = summary(&manager, &id).await.unwrap();
    assert_eq!(summary.total, 31);
    assert_eq!(
        summary.aggregates.len(),
        2,
        "one per source, never per call"
    );
    let tool = summary
        .aggregates
        .iter()
        .find(|a| a.origin == DecisionOrigin::Tool)
        .unwrap();
    assert_eq!(
        (tool.count, tool.passed, tool.failed, tool.errors),
        (30, 9, 18, 3)
    );
    assert_eq!(tool.label, "decide");
    assert_eq!(summary.recent_turns.len(), 2);
    assert!(summary.recent_turns.iter().all(|t| t.turn_id == "turn-1"));

    let counts = count_for_sessions(&manager, &[id.clone(), quiet.clone()])
        .await
        .unwrap();
    assert_eq!((counts[&id], counts[&quiet]), (31, 0));

    // History's per-chat count rides the full listing, and only where it is
    // not zero.
    let listed = manager.list_sessions().await.unwrap();
    let count_of = |wanted: &str| {
        listed
            .iter()
            .find(|s| s.id == wanted)
            .map(|s| s.decision_count)
            .unwrap()
    };
    assert_eq!(count_of(&id), Some(31));
    assert_eq!(count_of(&quiet), None);
    let wire = serde_json::to_value(listed.iter().find(|s| s.id == quiet).unwrap()).unwrap();
    assert!(wire.get("decision_count").is_none(), "absent, not 0");

    // Deleting the chat takes every row with it.
    manager.delete_session(&id).await.unwrap();
    assert_eq!(
        list(&manager, &id, &DecisionQuery::default())
            .await
            .unwrap()
            .total,
        0
    );
    assert_eq!(summary_total(&manager, &id).await, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 31);
}

async fn summary_total(manager: &SessionManager, id: &str) -> u64 {
    summary(manager, id).await.unwrap().total
}

async fn raw_pool(db: &std::path::Path) -> sqlx::SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(db))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_schema_20_store_upgrades_and_keeps_its_chats() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = dir.path().join("sessions").join("sessions.db");
    let id = {
        let manager = SessionManager::new(dir.path().into());
        let id = chat(&manager, &dir).await;
        manager.close().await;
        id
    };
    // Back to what a build before the decision log left on disk.
    {
        let pool = raw_pool(&db).await;
        sqlx::query("DROP TABLE decisions")
            .execute(&pool)
            .await
            .unwrap();
        // A fresh store records only the version it was created at, so the
        // counter is restamped rather than trimmed.
        sqlx::query("DELETE FROM schema_version")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO schema_version (version) VALUES (20)")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    let manager = Arc::new(SessionManager::new(dir.path().into()));
    let listed = manager.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1, "the chat survived the upgrade");
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].message_count, 1);
    assert_eq!(listed[0].decision_count, None);
    let conversation = manager
        .get_session(&id, true)
        .await
        .unwrap()
        .conversation
        .unwrap();
    assert_eq!(
        conversation.messages()[0].as_concat_text(),
        "Find the MS patients."
    );

    // The upgraded store takes rows, and lists them on the chat.
    let service = DecisionService::new(Arc::new(OneModel {
        calls: Arc::new(AtomicUsize::new(0)),
    }))
    .with_default_model(None)
    .with_use_gate(Arc::new(NoCrew))
    .with_sink(Arc::new(SqliteDecisionSink {
        session_manager: Arc::clone(&manager),
    }));
    service
        .decide(
            Some(&DecisionSession::new(
                &id,
                SessionClassification::Public,
                true,
            )),
            None,
            &DecisionRequest {
                images: Vec::new(),
                questions: has_ms(),
                context: DecisionContext::Text("MS".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(summary_total(&manager, &id).await, 1);
    manager.close().await;

    let pool = raw_pool(&db).await;
    let versions: Vec<i64> = sqlx::query_scalar("SELECT version FROM schema_version")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(versions.contains(&21), "arm 21 ran: {versions:?}");
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'decisions' \
         ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for wanted in [
        "idx_decisions_batch",
        "idx_decisions_origin",
        "idx_decisions_session",
        "idx_decisions_turn",
    ] {
        assert!(indexes.iter().any(|i| i == wanted), "{wanted}: {indexes:?}");
    }
    pool.close().await;
}

/// Arm 21 never runs on a store a development build already stamped 21; the
/// reconcile creates the table there anyway.
#[tokio::test]
async fn a_store_stamped_21_without_the_table_still_gets_it() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = dir.path().join("sessions").join("sessions.db");
    let id = {
        let manager = SessionManager::new(dir.path().into());
        let id = chat(&manager, &dir).await;
        manager.close().await;
        id
    };
    {
        let pool = raw_pool(&db).await;
        sqlx::query("DROP TABLE decisions")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let manager = SessionManager::new(dir.path().into());
    assert_eq!(summary_total(&manager, &id).await, 0);
    let listed = manager.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1, "the full listing reads the table");
    manager.close().await;
}

const JOEY: &str = "decision-models/baseten-joey-2b-latest";

/// One `token_events` row: key, provider, model, input, output.
type LedgerEvent = (String, String, String, Option<i64>, Option<i64>);

/// Opens the one model it holds, whatever is asked for.
struct Opens(Arc<dyn DecisionModel>);

#[async_trait]
impl DecisionModelSource for Opens {
    async fn list(&self) -> Vec<DecisionModelEntry> {
        Vec::new()
    }
    async fn open(&self, _: &DecisionModelRef) -> DecisionResult<Arc<dyn DecisionModel>> {
        Ok(Arc::clone(&self.0))
    }
}

/// A Baseten answer that cannot be read was billed: the failure row keeps its
/// tokens, the usage ledger counts it once under the row's id at Baseten's
/// price, and the chat's last activity does not move (R-30).
#[tokio::test]
async fn a_malformed_system_one_answer_is_counted_in_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "joey-2b-0.3",
            "answers": {"has_ms": {"type": "choice", "choice": "continue"}},
            "usage": {"input_tokens": 42, "output_tokens": 1}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let joey: Arc<dyn DecisionModel> = Arc::new(
        SystemOneAdapter::baseten(
            &server.uri(),
            "synthetic-test-key".into(),
            baseten_entry(JOEY, 16_384),
        )
        .unwrap(),
    );

    let dir = tempfile::TempDir::new().unwrap();
    let manager = Arc::new(SessionManager::new(dir.path().into()));
    let id = chat(&manager, &dir).await;
    let pool = raw_pool(&dir.path().join("sessions").join("sessions.db")).await;
    // An old activity stamp, so a write that moved it would show.
    sqlx::query("UPDATE sessions SET updated_at = '2026-01-01 00:00:00' WHERE id = ?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();

    let service = DecisionService::new(Arc::new(Opens(joey)))
        .with_default_model(None)
        .with_use_gate(Arc::new(NoCrew))
        .with_sink(Arc::new(SqliteDecisionSink {
            session_manager: Arc::clone(&manager),
        }));
    let err = service
        .decide(
            Some(&DecisionSession::new(
                &id,
                SessionClassification::Public,
                true,
            )),
            Some(&DecisionModelRef::new("baseten_decision", JOEY)),
            &DecisionRequest {
                images: Vec::new(),
                questions: has_ms(),
                context: DecisionContext::Text("SYNTHETIC NOTE: RRMS since 2019.".into()),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, biorouter::decision::DecisionError::Malformed { .. }),
        "{err:?}"
    );

    // The failure row carries the tokens.
    let rows = list(&manager, &id, &DecisionQuery::default())
        .await
        .unwrap();
    assert_eq!(rows.total, 1);
    let row = &rows.records[0];
    assert_eq!(row.outcome, DecisionOutcome::Error);
    assert_eq!((row.input_tokens, row.output_tokens), (Some(42), Some(1)));
    assert!(
        row.error
            .as_deref()
            .is_some_and(|e| e.contains("could not be read")),
        "{:?}",
        row.error
    );

    // One ledger row under the decision's own id, keyed by the slug the price
    // table knows.
    let events: Vec<LedgerEvent> = sqlx::query_as(
        "SELECT event_key, provider, model_id, input_tokens, output_tokens \
           FROM token_events WHERE session_id = ?",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        vec![(
            format!("decision:{}", row.id),
            "baseten_decision".to_string(),
            JOEY.to_string(),
            Some(42),
            Some(1),
        )]
    );

    // The chat's usage counts one decision request, and it has a price.
    let usage = manager.get_session_model_usage(&id).await.unwrap();
    let decision = usage
        .iter()
        .find(|row| row.provider.as_deref() == Some("baseten_decision"))
        .unwrap_or_else(|| panic!("a decision row: {usage:?}"));
    assert_eq!(decision.turns, 1, "one request");
    assert_eq!((decision.input_tokens, decision.output_tokens), (42, 1));
    let cost = biorouter::providers::pricing::estimate_cost_usd(
        "baseten_decision",
        decision.model_id.as_deref().unwrap(),
        decision.input_tokens as u64,
        decision.output_tokens as u64,
    )
    .expect("joey-1 has a price");
    assert!(cost > 0.0, "{cost}");

    let updated_at: String =
        sqlx::query_scalar("SELECT CAST(updated_at AS TEXT) FROM sessions WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        updated_at, "2026-01-01 00:00:00",
        "a decision's usage is not activity (R-30)"
    );
    pool.close().await;
    drop_mock_server(server).await;
}

/// Drop `server` where tokio's cooperative budget cannot stop it.
///
/// wiremock's `MockServer` checks its expectations when dropped (the `expect(1)`
/// above included), inside `futures::executor::block_on`, which takes tokio
/// `RwLock` reads. Dropped in a poll that has spent tokio's per-poll budget, as
/// closing a pool just before can, each read answers `Pending` and wakes itself,
/// and the nested executor polls it again forever. Unconstrained, the reads go
/// through and a missed expectation still fails the test.
async fn drop_mock_server(server: MockServer) {
    tokio::task::coop::unconstrained(async move { drop(server) }).await;
}

/// How [`Billed`] answers. Each is billed 42 input and 1 output token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answers {
    /// A reading of the question asked.
    Readable,
    /// An answer the adapter could not read.
    Unreadable,
    /// A reading of a question nobody asked, so the one asked has no answer.
    OffTopic,
}

/// A Baseten decision model that answers at once.
struct Billed(Answers);

#[async_trait]
impl DecisionModel for Billed {
    fn model_ref(&self) -> DecisionModelRef {
        DecisionModelRef::new("baseten_decision", JOEY)
    }
    fn display_name(&self) -> String {
        "joey-1".to_string()
    }
    fn tier(&self) -> ProviderTier {
        ProviderTier::Public
    }
    fn affiliation(&self) -> Option<ModelAffiliation> {
        None
    }
    fn caps(&self) -> DecisionCaps {
        DecisionCaps {
            max_images: 0,
            kinds: vec![DecisionKindTag::Binary],
            max_questions: 64,
            context_tokens: 16_384,
            max_concurrency: 4,
            max_request_bytes: None,
            local: false,
        }
    }
    async fn decide(&self, request: &DecisionRequest) -> DecisionResult<ModelVerdicts> {
        let usage = DecisionUsage {
            input_tokens: Some(42),
            output_tokens: Some(1),
        };
        let question = match self.0 {
            Answers::Unreadable => {
                return Err(
                    DecisionError::malformed("joey-1", "the answer was not JSON")
                        .with_billed_usage(usage),
                )
            }
            Answers::Readable => request.questions.keys().next().unwrap().clone(),
            Answers::OffTopic => "not_asked".to_string(),
        };
        Ok(ModelVerdicts {
            verdicts: vec![QuestionVerdict {
                question,
                probabilities: IndexMap::from([
                    ("yes".to_string(), 0.96),
                    ("no".to_string(), 0.04),
                ]),
                source: ProbabilitySource::Native,
                calibrated: true,
                reported_choice: None,
                raw: json!({"yes": 0.96}),
            }],
            usage,
            served_model: Some("joey-2b-0.3".to_string()),
        })
    }
}

/// The production sink, holding each row a caller writes until `release`,
/// once its write has started (`started`), so a test can stop the caller
/// there.
struct HeldRows {
    inner: SqliteDecisionSink,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl DecisionSink for HeldRows {
    async fn record(&self, entry: DecisionLogEntry) -> anyhow::Result<()> {
        self.started.notify_one();
        self.release.notified().await;
        self.inner.record(entry).await
    }
    async fn record_as(&self, id: &str, entry: DecisionLogEntry) -> anyhow::Result<()> {
        self.started.notify_one();
        self.release.notified().await;
        self.inner.record_as(id, entry).await
    }
    async fn record_late(&self, id: &str, entry: DecisionLogEntry) -> anyhow::Result<()> {
        self.inner.record_late(id, entry).await
    }
}

/// A caller stopped after its model answered in time, while the answer's row
/// is being stored (Stop or an overdue steer around a monitor, an HTTP client
/// that went away), does not take the store with it: the chat gets exactly one
/// decision row carrying the tokens and exactly one usage-ledger event for it,
/// by the time a process about to exit has settled. Nothing else would store
/// that answer, because the caller read it, so it is no late answer. The same
/// holds for an answer that could not be read, or did not answer the
/// question, and was billed all the same.
#[tokio::test]
async fn a_caller_stopped_while_its_answer_is_stored_still_logs_and_bills_it_once() {
    for answers in [Answers::Readable, Answers::Unreadable, Answers::OffTopic] {
        let dir = tempfile::TempDir::new().unwrap();
        let manager = Arc::new(SessionManager::new(dir.path().into()));
        let id = chat(&manager, &dir).await;
        let pool = raw_pool(&dir.path().join("sessions").join("sessions.db")).await;
        let sink = Arc::new(HeldRows {
            inner: SqliteDecisionSink {
                session_manager: Arc::clone(&manager),
            },
            started: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let service = DecisionService::new(Arc::new(Opens(Arc::new(Billed(answers)))))
            .with_default_model(None)
            .with_use_gate(Arc::new(NoCrew))
            .with_sink(sink.clone());
        let session = DecisionSession::new(&id, SessionClassification::Public, true);
        let joey = DecisionModelRef::new("baseten_decision", JOEY);
        let request = DecisionRequest {
            images: Vec::new(),
            questions: has_ms(),
            context: DecisionContext::Text("SYNTHETIC NOTE: RRMS since 2019.".into()),
        };
        tokio::select! {
            decided = service.decide(Some(&session), Some(&joey), &request) => {
                panic!("{answers:?}: the row is held, so the caller cannot finish: {decided:?}")
            }
            // The answer was read in time and its row's write has started:
            // the caller is stopped here.
            () = sink.started.notified() => {}
        }
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM decisions WHERE session_id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            stored, 0,
            "{answers:?}: nothing is stored while the row is held"
        );

        sink.release.notify_one();
        assert_eq!(
            settle_late_answers(std::time::Duration::from_secs(10)).await,
            0,
            "{answers:?}: the store settles"
        );

        let rows = list(&manager, &id, &DecisionQuery::default())
            .await
            .unwrap();
        assert_eq!(rows.total, 1, "{answers:?}: exactly one decision row");
        let row = &rows.records[0];
        let outcome = if answers == Answers::Readable {
            DecisionOutcome::Passed
        } else {
            DecisionOutcome::Error
        };
        assert_eq!(row.outcome, outcome, "{answers:?}");
        assert_eq!(
            (row.input_tokens, row.output_tokens),
            (Some(42), Some(1)),
            "{answers:?}: the row carries the tokens"
        );
        let events: Vec<LedgerEvent> = sqlx::query_as(
            "SELECT event_key, provider, model_id, input_tokens, output_tokens \
               FROM token_events WHERE session_id = ?",
        )
        .bind(&id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            events,
            vec![(
                format!("decision:{}", row.id),
                "baseten_decision".to_string(),
                JOEY.to_string(),
                Some(42),
                Some(1),
            )],
            "{answers:?}: exactly one ledger event, under the row's id"
        );
        pool.close().await;
    }
}
