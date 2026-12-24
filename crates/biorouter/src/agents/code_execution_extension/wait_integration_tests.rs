use super::*;
use crate::execution::manager::AgentManager;
use crate::privacy::ProviderTier;
use crate::tool_monitor::jobs::{self, JobCheck, LocalKind};

async fn shared_harness(results: Vec<CallToolResult>) -> Harness {
    harness_in(
        results,
        tempfile::tempdir().unwrap(),
        Arc::new(crate::session::SessionManager::instance()),
    )
    .await
}

async fn register_job(harness: &Harness, id: &str, check: JobCheck) {
    let incarnation = harness
        .client
        .context
        .session_manager
        .session_incarnation(&harness.session_id)
        .await
        .unwrap()
        .unwrap();
    jobs::remember_for_test(&harness.session_id, id, incarnation, check);
}

#[tokio::test]
async fn wait_for_job_id_routes_dispatched_checks() {
    let first = shared_harness(vec![operation_status(job("completed"), "completed")]).await;
    let second = shared_harness(vec![]).await;
    register_job(
        &first,
        "registered-job",
        JobCheck::Dispatched {
            tool: "fixture__status".into(),
            arguments: object(serde_json::json!({"job_id": "registered-job"})).unwrap(),
        },
    )
    .await;

    let args = serde_json::json!({"job_id": "registered-job"});
    let other = wait_for(&second, args.clone()).await;
    assert!(text_of(&other).contains("Unknown job ID"));
    assert_eq!(second.calls.load(Ordering::SeqCst), 0);
    let result = wait_for(&first, args).await;
    assert_eq!(result.structured_content.unwrap()["job_state"], "completed");
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);

    let result = execute(
        &first,
        r#"
        const report = wait_for({job_id: "registered-job"});
        record_result(report.job_state);
    "#,
    )
    .await;
    assert!(text_of(&result).contains("completed"), "{}", text_of(&result));
    assert_eq!(first.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_resolved_dispatched_job_still_needs_an_importable_tool() {
    let harness = shared_harness(vec![]).await;
    register_job(
        &harness,
        "unavailable-check",
        JobCheck::Dispatched {
            tool: "unlisted__status".into(),
            arguments: JsonObject::new(),
        },
    )
    .await;
    let direct = wait_for(&harness, serde_json::json!({"job_id": "unavailable-check"})).await;
    assert!(text_of(&direct).contains("is not a tool this chat can call"));
    let script = execute(&harness, r#"wait_for({job_id: "unavailable-check"});"#).await;
    assert!(text_of(&script).contains("is not a tool this chat can call"));
    assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn local_job_ids_reach_their_status_readers() {
    let harness = shared_harness(vec![]).await;
    for (id, kind, expected) in [
        ("missing-tool", LocalKind::Tool, "Invalid tool job arguments"),
        (
            "missing-transfer",
            LocalKind::Transfer,
            "Transfer request unavailable or refused",
        ),
    ] {
        register_job(&harness, id, JobCheck::Local(kind)).await;
        let result = wait_for(&harness, serde_json::json!({"job_id": id})).await;
        assert!(text_of(&result).contains(expected), "{}", text_of(&result));
        assert_eq!(result.structured_content.unwrap()["checks"], 1);
    }
}

#[tokio::test]
async fn wait_for_job_id_respects_a_private_tool_jobs_reach() {
    use crate::agents::background_tool_job::{submit_with_fingerprint_and_turn, JobRequest};
    use crate::privacy::{CallCapability, ProviderTier};

    let harness = shared_harness(vec![]).await;
    let sessions = &harness.client.context.session_manager;
    let incarnation = sessions
        .session_incarnation(&harness.session_id)
        .await
        .unwrap()
        .unwrap();
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let admitted = crate::agents::tool_execution::ToolCallResult {
        result: Box::new(Box::pin(async {
            Ok(CallToolResult::success(vec![Content::text(
                "private fixture",
            )]))
        })),
        notification_stream: None,
    };
    let start = submit_with_fingerprint_and_turn(
        Arc::clone(sessions),
        JobRequest {
            session_id: &harness.session_id,
            incarnation,
            request_id: "private-job-test",
            tool_name: "fixture__private_status",
            capability: cap,
        },
        admitted,
        CancellationToken::new(),
        None,
        Some(CancellationToken::new()),
    )
    .await
    .unwrap();
    let id = start.structured_content.unwrap()["job_id"].clone();
    assert!(id.is_string());
    let args = serde_json::json!({"job_id": id});
    let restricted = wait_for(&harness, args.clone()).await;
    assert!(text_of(&restricted).contains("Tool job unavailable"));
    assert!(!text_of(&restricted).contains("private fixture"));
    let allowed = harness
        .client
        .handle_wait_for(
            &harness.session_id,
            cap,
            object(args),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.structured_content.unwrap()["job_state"], "completed");
}

#[tokio::test]
async fn script_watch_job_accepts_a_job_id() {
    let harness = harness(vec![]).await;
    let incarnation = harness
        .client
        .context
        .session_manager
        .session_incarnation(&harness.session_id)
        .await
        .unwrap()
        .unwrap();
    watch::install_contract_test_host(&harness.session_id, incarnation);
    let mut start = CallToolResult::success(vec![]);
    jobs::record_local(
        &harness.session_id,
        "registered-job",
        incarnation,
        (LocalKind::Tool, "fixture job"),
        ProviderTier::Public,
        CancellationToken::new(),
        &mut start,
    )
    .await;
    let result = execute(
        &harness,
        r#"record_result(watch_job({job_id: "registered-job"}));"#,
    )
    .await;
    let text = text_of(&result);
    assert_ne!(result.is_error, Some(true), "{text}");
    assert!(text.contains(r#""state": "already""#), "{text}");
    assert!(text.contains(r#""job_id": "registered-job""#), "{text}");
    assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
}

async fn queue_steer(harness: &Harness) -> (Arc<AgentManager>, Arc<crate::agents::Agent>) {
    let manager = AgentManager::instance().await.unwrap();
    let agent = Arc::new(crate::agents::Agent::with_config(
        crate::agents::AgentConfig::new(
            harness.client.context.session_manager.clone(),
            crate::config::permission::PermissionManager::instance(),
            None,
            crate::config::BioRouterMode::Auto,
        ),
    ));
    agent.open_for_turn(crate::agents::TurnId::new("waiting-turn"));
    agent
        .try_queue_soft_interrupt("Stop waiting".into(), None)
        .unwrap();
    manager
        .register_agent(harness.session_id.clone(), agent.clone())
        .await;
    (manager, agent)
}

#[tokio::test]
async fn wait_for_ends_on_a_person_steer() {
    let harness = harness(vec![job("running")]).await;
    let (manager, agent) = queue_steer(&harness).await;
    let result = wait_for(&harness, serde_json::json!({"tool": "fixture__status"})).await;
    manager.deregister_agent_if_same(&harness.session_id, &agent).await;
    assert_eq!(result.structured_content.unwrap()["state"], "steered");
}

#[tokio::test]
async fn a_steer_in_a_script_spends_the_wait_budget() {
    let harness = harness(vec![]).await;
    let (manager, agent) = queue_steer(&harness).await;
    let result = execute(
        &harness,
        r#"
        sleep(5);
        try {
            sleep(5);
            record_result("second sleep completed");
        } catch (error) {
            record_result(error.message);
        }
    "#,
    )
    .await;
    manager.deregister_agent_if_same(&harness.session_id, &agent).await;
    assert!(text_of(&result).contains("already waited 270 s"), "{}", text_of(&result));
}
