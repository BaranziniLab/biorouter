//! Admission for a daemon HTTP caller, independent of the chat provider's reach.

use std::future::Future;
use std::sync::Arc;

use anyhow::Result;
use rmcp::model::{CallToolRequestParams, CallToolResult, ErrorCode, ErrorData};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{argument_fingerprint, submit_with_fingerprint, JobReach, JobRequest};
use crate::agents::reply_parts::{background_control_available, can_request_background, TOOL_JOB};
use crate::agents::script_call_gate::{judging_script_calls, ScriptCallGate, ScriptCallVerdict};
use crate::agents::Agent;
use crate::hooks::HookEvent;
use crate::permission::tool_risk::ToolRiskRegistry;
use crate::privacy::CallCapability;
use crate::session::{Session, SessionManager};

fn refused() -> anyhow::Error {
    ErrorData::new(
        ErrorCode::INVALID_REQUEST,
        "Direct background tool call unavailable",
        None,
    )
    .into()
}

async fn without_direct_authority<F: Future>(future: F) -> F::Output {
    crate::native_client::scope(None, crate::user_surface::without_human_surface(future)).await
}

async fn check_session(
    manager: &SessionManager,
    session: &Session,
    incarnation: i64,
) -> Result<()> {
    let facts = manager
        .dictation_session_facts(&session.id)
        .await?
        .ok_or_else(refused)?;
    if facts.incarnation != incarnation
        || JobReach::from_admission(CallCapability::public_enforced(), &facts).is_none()
    {
        return Err(refused());
    }
    Ok(())
}

async fn admission_risks(agent: &Agent, session: &Session, name: &str) -> Result<ToolRiskRegistry> {
    let manager = &agent.extension_manager;
    if !can_request_background(name)
        || manager.person_tool(name).await.is_some()
        || agent.is_frontend_tool(name).await
        || !background_control_available(manager).await
        || manager
            .spawn_tool_clamp()
            .is_some_and(|clamp| clamp.refusal_for_extension_call(TOOL_JOB, None).is_some())
    {
        return Err(refused());
    }
    let tools = manager
        .get_prefixed_tools_for_capability(CallCapability::public_enforced())
        .await?;
    if ![name, TOOL_JOB]
        .iter()
        .all(|required| tools.iter().any(|t| t.name.as_ref() == *required))
    {
        return Err(refused());
    }
    for event in [HookEvent::PostToolUse, HookEvent::PostToolUseFailure] {
        if agent
            .hooks_manager
            .has_hooks(event, Some(name), &session.working_dir)
            .await
            || agent
                .hooks_manager
                .has_session_hooks(&session.id, event)
                .await
        {
            return Err(refused());
        }
    }
    let risks = ToolRiskRegistry::new();
    risks.refresh_from_tools(&tools);
    Ok(risks)
}

pub async fn start(
    agent: &Agent,
    session: &Session,
    incarnation: i64,
    request_id: Uuid,
    call: CallToolRequestParams,
) -> Result<CallToolResult> {
    let fingerprint = argument_fingerprint(request_id, &call)?;
    let capability = CallCapability::public_enforced();
    check_session(&agent.config.session_manager, session, incarnation).await?;
    let risks = admission_risks(agent, session, &call.name).await?;
    let gate = Arc::new(ScriptCallGate::new(
        Arc::clone(&agent.tool_inspection_manager),
        agent.config.biorouter_mode,
        session.clone(),
        agent.hooks_manager(),
        Some(Arc::clone(&agent.config.session_manager)),
    ));
    let stop = CancellationToken::new();
    let cancel_preparation = stop.clone().drop_guard();
    let verdict =
        without_direct_authority(gate.judge(call.clone(), capability, &risks, &stop)).await;
    let ScriptCallVerdict::Run(approved) = verdict else {
        return Err(refused());
    };
    // The HTTP boundary inspected the original arguments. A rewrite needs a new request.
    if approved.name != call.name || approved.arguments != call.arguments {
        return Err(refused());
    }
    check_session(&agent.config.session_manager, session, incarnation).await?;
    let mut admitted = without_direct_authority(agent.extension_manager.dispatch_tool_call(
        &session.id,
        approved,
        capability,
        stop.clone(),
    ))
    .await?;
    admitted.result = if crate::agents::code_execution_extension::is_execute_code_call(&call.name) {
        Box::new(Box::pin(without_direct_authority(judging_script_calls(
            gate,
            admitted.result,
        ))))
    } else {
        Box::new(Box::pin(without_direct_authority(admitted.result)))
    };
    let key = format!("http-tool-job/{request_id}");
    let receipt = submit_with_fingerprint(
        Arc::clone(&agent.config.session_manager),
        JobRequest {
            session_id: &session.id,
            incarnation,
            request_id: &key,
            tool_name: &call.name,
            capability,
        },
        admitted,
        stop,
        Some(&fingerprint),
    )
    .await?;
    cancel_preparation.disarm();
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn direct_start_rejects_a_stale_chat_incarnation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let manager = SessionManager::new_ephemeral(root.path().join("state"));
        let session = manager
            .create_session(
                root.path().to_owned(),
                "synthetic job".into(),
                crate::session::SessionType::User,
            )
            .await?;
        let incarnation = manager.session_incarnation(&session.id).await?.unwrap();
        check_session(&manager, &session, incarnation).await?;
        assert!(
            check_session(&manager, &session, incarnation.wrapping_add(1))
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn detached_result_cannot_park_a_card_or_claim_a_native_client() {
        let result = without_direct_authority(async {
            assert!(crate::user_surface::no_human_surface());
            assert!(crate::native_client::current().is_none());
        });
        let lease = crate::native_client::NativeClientLease::register().unwrap();
        tokio::spawn(crate::native_client::scope(Some(lease.client()), async {
            assert!(crate::native_client::current().is_some());
            result.await;
            assert!(crate::native_client::current().is_some());
        }))
        .await
        .unwrap();
    }
}
