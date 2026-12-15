use crate::agents::operation_outcome::{OperationOutcome, OperationStatus, OPERATION_META_KEY};
use crate::conversation::message::{Message, MessageContent};
use crate::session::{Session, SessionManager};
use crate::tool_monitor::job_status::{self, JobActivity};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const STATE_KEY: &str = "verification_receipts";
const STATE_VERSION: &str = "v1";
const MAX_RECEIPTS: usize = 32;
const MAX_RECEIPT_BYTES: usize = 4 * 1024;
pub(crate) const MAX_DECLARED_INPUTS: usize = 8;
const MAX_INPUT_ID_BYTES: usize = 128;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct SourceCall {
    pub session_id: String,
    pub call_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct VerificationReceipt {
    pub artifact_id: String,
    pub artifact_revision: String,
    pub check: String,
    pub passed: bool,
    pub source_calls: Vec<SourceCall>,
    /// Earlier current-session calls whose relationship to the artifact was declared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_input_call_ids: Vec<String>,
}

pub(crate) fn validate_input_ids(ids: &[String]) -> Result<()> {
    ensure!(
        ids.len() <= MAX_DECLARED_INPUTS && ids.iter().all(|id| valid_input_id(id)),
        "invalid declared input call IDs"
    );
    Ok(())
}

fn valid_input_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_INPUT_ID_BYTES
        && !id.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

/// Eligible references from one authorized, already-read transcript snapshot.
pub(crate) fn eligible_input_ids(messages: &[Message]) -> Vec<String> {
    use std::collections::HashMap;

    let mut pairs = HashMap::new();
    let mut ordered = Vec::new();
    for content in messages.iter().flat_map(|message| &message.content) {
        match content {
            MessageContent::ToolRequest(req) => {
                pairs
                    .entry(req.id.as_str())
                    .and_modify(|entry| *entry = None)
                    .or_insert_with(|| req.tool_call.as_ref().ok());
            }
            MessageContent::ToolResponse(resp) => {
                let request = pairs.insert(resp.id.as_str(), None).flatten();
                if request
                    .zip(resp.tool_result.as_ref().ok())
                    .is_some_and(|(call, result)| is_completed_input(call.name.as_ref(), result))
                {
                    ordered.push(&resp.id);
                }
            }
            _ => {}
        }
    }
    // Only unambiguous request/response pairs can be declared.
    let mut counts = HashMap::new();
    for content in messages.iter().flat_map(|message| &message.content) {
        match content {
            MessageContent::ToolRequest(req) => *counts.entry(req.id.as_str()).or_insert(0) += 1,
            MessageContent::ToolResponse(resp) => *counts.entry(resp.id.as_str()).or_insert(0) += 1,
            _ => {}
        }
    }
    ordered
        .into_iter()
        .rev()
        .filter(|id| counts.get(id.as_str()) == Some(&2) && valid_input_id(id))
        .take(MAX_DECLARED_INPUTS * 4)
        .cloned()
        .collect()
}

fn completed_operation(value: &Value) -> bool {
    OperationOutcome::from_value(value).is_some_and(|operation| {
        operation.status == OperationStatus::Completed && operation.error.is_none()
    })
}

fn is_completed_input(tool: &str, result: &rmcp::model::CallToolResult) -> bool {
    if result.is_error == Some(true)
        || crate::guardrails::secret_output::redaction_of(result).is_some()
        || matches!(
            tool,
            "workspace_read_panel"
                | "workspace__workspace_read_panel"
                | "workspace_capture_panel"
                | "workspace__workspace_capture_panel"
                | "workspace_show_in_panel"
                | "workspace__workspace_show_in_panel"
        )
    {
        return false;
    }
    let operation = result
        .meta
        .as_ref()
        .and_then(|meta| meta.get(OPERATION_META_KEY));
    let complete = match operation {
        Some(value) => completed_operation(value),
        None => {
            job_status::activity_of_result(tool, result) == JobActivity::Unknown
                && result
                    .content
                    .iter()
                    .filter_map(|content| content.as_text())
                    .all(|text| job_status::state_word_activity(&text.text) == JobActivity::Unknown)
        }
    };
    if !complete {
        return false;
    }
    if !crate::agents::code_execution_extension::is_execute_code_call(tool) {
        return true;
    }
    result.meta.as_ref().is_some_and(|meta| {
        meta.get("biorouter/tool-calls-dropped").is_none()
            && meta
                .get("biorouter/tool-calls")
                .and_then(Value::as_array)
                .is_some_and(|calls| {
                    !calls.is_empty()
                        && calls.iter().all(|call| {
                            call.get("status").and_then(Value::as_str) == Some("ok")
                                && call.get("operation").is_some_and(completed_operation)
                        })
                })
    })
}

fn decode(value: Option<&Value>) -> Result<Vec<VerificationReceipt>> {
    match value {
        Some(value) => Ok(serde_json::from_value(value.clone())?),
        None => Ok(Vec::new()),
    }
}

/// Record a verdict from a trusted verifier that ran the check on the stated
/// revision and observed the referenced calls. Re-submitting the same receipt
/// is idempotent while retained. The session keeps its latest 32 distinct
/// receipts, each capped at 4 KiB of JSON. Returns false if the session
/// incarnation has gone away.
pub async fn record(
    manager: &SessionManager,
    session_id: &str,
    incarnation: i64,
    mut receipt: VerificationReceipt,
) -> Result<bool> {
    ensure!(
        [
            &receipt.artifact_id,
            &receipt.artifact_revision,
            &receipt.check,
        ]
        .iter()
        .all(|field| !field.trim().is_empty()),
        "verification requires an artifact, revision, and check"
    );
    ensure!(
        !receipt.source_calls.is_empty()
            && receipt.source_calls.iter().all(|call| {
                !call.session_id.trim().is_empty() && !call.call_id.trim().is_empty()
            }),
        "verification requires source call references"
    );
    validate_input_ids(&receipt.declared_input_call_ids)?;
    receipt.declared_input_call_ids.sort_unstable();
    receipt.declared_input_call_ids.dedup();
    receipt.source_calls.sort_unstable();
    receipt.source_calls.dedup();
    ensure!(
        serde_json::to_vec(&receipt)?.len() <= MAX_RECEIPT_BYTES,
        "verification receipt exceeds the size limit"
    );

    Ok(manager
        .update_extension_data_for_incarnation(session_id, incarnation, move |data| {
            let mut receipts = decode(data.get_extension_state(STATE_KEY, STATE_VERSION))?;
            if let Some(existing) = receipts.iter().find(|existing| {
                existing.artifact_id == receipt.artifact_id
                    && existing.artifact_revision == receipt.artifact_revision
                    && existing.check == receipt.check
                    && existing.source_calls == receipt.source_calls
            }) {
                ensure!(
                    existing.passed == receipt.passed
                        && existing.declared_input_call_ids == receipt.declared_input_call_ids,
                    "source calls already have different evidence for this check"
                );
            } else {
                receipts.push(receipt);
                drop(receipts.drain(..receipts.len().saturating_sub(MAX_RECEIPTS)));
                data.set_extension_state(STATE_KEY, STATE_VERSION, serde_json::to_value(receipts)?);
            }
            Ok(())
        })
        .await?
        .is_some())
}

/// Read the check receipts for this exact artifact revision.
pub fn for_revision(
    session: &Session,
    artifact_id: &str,
    artifact_revision: &str,
) -> Result<Vec<VerificationReceipt>> {
    Ok(for_artifact(session, artifact_id)?
        .into_iter()
        .filter(|receipt| receipt.artifact_revision == artifact_revision)
        .collect())
}

pub(crate) fn for_artifact(
    session: &Session,
    artifact_id: &str,
) -> Result<Vec<VerificationReceipt>> {
    let receipts = decode(
        session
            .extension_data
            .get_extension_state(STATE_KEY, STATE_VERSION),
    )?;
    Ok(receipts
        .into_iter()
        .filter(|receipt| receipt.artifact_id == artifact_id)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionType;

    #[test]
    fn declared_inputs_require_an_earlier_successful_completed_pair() {
        let request = |id: &str| {
            Message::assistant().with_tool_request(
                id,
                Ok(rmcp::model::CallToolRequestParams {
                    task: None,
                    name: "fixture__query".into(),
                    arguments: None,
                    meta: None,
                }),
            )
        };
        let mut running = rmcp::model::CallToolResult::success(vec![]);
        running.meta = Some(rmcp::model::Meta(
            [(
                OPERATION_META_KEY.into(),
                serde_json::json!({
                    "version": 1, "id": "fixture-op", "status": "running"
                }),
            )]
            .into_iter()
            .collect(),
        ));
        let mut completed = running.clone();
        completed.meta.as_mut().unwrap().insert(
            OPERATION_META_KEY.into(),
            serde_json::json!({
                "version": 1, "id": "fixture-op", "status": "completed"
            }),
        );
        let response = |id: &str, value| Message::user().with_tool_response(id, Ok(value));
        let messages = vec![
            request("running"),
            response("running", running),
            request("completed"),
            response("completed", completed),
            request("failed"),
            response("failed", rmcp::model::CallToolResult::error(vec![])),
            request("verify"),
            request("late"),
            response("late", rmcp::model::CallToolResult::success(vec![])),
        ];
        assert_eq!(eligible_input_ids(&messages[..7]), vec!["completed"]);
        assert_eq!(eligible_input_ids(&messages), vec!["late", "completed"]);
        let mut ambiguous = messages;
        ambiguous.push(request("completed"));
        assert_eq!(eligible_input_ids(&ambiguous), vec!["late"]);

        let mut nested = rmcp::model::CallToolResult::success(vec![]);
        let records = |entry| {
            rmcp::model::Meta(
                [("biorouter/tool-calls".into(), serde_json::json!([entry]))]
                    .into_iter()
                    .collect(),
            )
        };
        nested.meta = Some(records(serde_json::json!({ "status": "ok" })));
        assert!(!is_completed_input("code_execution__execute_code", &nested));
        nested.meta = Some(records(serde_json::json!({
            "status": "ok", "operation": { "version": 1, "id": "nested", "status": "completed" }
        })));
        assert!(is_completed_input("code_execution__execute_code", &nested));
        for status in ["running", "queued", "failed", "cancelled", "completed"] {
            let mut untyped = rmcp::model::CallToolResult::success(vec![]);
            untyped.structured_content = Some(serde_json::json!({ "status": status }));
            assert!(!is_completed_input("fixture__query", &untyped));
        }
        let untyped =
            rmcp::model::CallToolResult::success(vec![rmcp::model::Content::text("running")]);
        assert!(!is_completed_input("fixture__query", &untyped));
        assert!(validate_input_ids(&["x".repeat(MAX_INPUT_ID_BYTES + 1)]).is_err());
        assert!(validate_input_ids(&vec!["x".into(); MAX_DECLARED_INPUTS + 1]).is_err());
    }

    #[tokio::test]
    async fn verification_receipts_survive_session_reload_and_match_exact_revision() {
        let temp = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(temp.path().to_owned());
        let session = manager
            .create_session(
                temp.path().to_owned(),
                "verification".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let id = &session.id;
        let incarnation = manager.session_incarnation(id).await.unwrap().unwrap();
        let receipt = VerificationReceipt {
            artifact_id: "report.html".into(),
            artifact_revision: "revision-1".into(),
            check: "rendered_html_guest_observed".into(),
            passed: true,
            source_calls: vec![SourceCall {
                session_id: id.to_owned(),
                call_id: "call-1".into(),
            }],
            declared_input_call_ids: Vec::new(),
        };

        assert!(record(&manager, id, incarnation, receipt.clone())
            .await
            .unwrap());
        let mut retried = receipt.clone();
        retried.source_calls.extend(receipt.source_calls.clone());
        assert!(record(&manager, id, incarnation, retried).await.unwrap());
        let mut conflicting = receipt.clone();
        conflicting.passed = false;
        assert!(record(&manager, id, incarnation, conflicting)
            .await
            .is_err());

        assert!(!record(&manager, id, incarnation ^ 1, receipt.clone())
            .await
            .unwrap());
        let mut missing_source = receipt.clone();
        missing_source.source_calls.clear();
        assert!(record(&manager, id, incarnation, missing_source)
            .await
            .is_err());

        drop(manager);
        let reopened = SessionManager::new(temp.path().to_owned());
        let reloaded = reopened.get_session(id, false).await.unwrap();
        assert_eq!(
            for_revision(&reloaded, "report.html", "revision-1").unwrap(),
            vec![receipt.clone()]
        );
        assert!(for_revision(&reloaded, "report.html", "revision-2")
            .unwrap()
            .is_empty());
        assert!(for_revision(&reloaded, "other.html", "revision-1")
            .unwrap()
            .is_empty());

        let mut oversized = receipt.clone();
        oversized.artifact_id = "a".repeat(MAX_RECEIPT_BYTES);
        assert!(record(&reopened, id, incarnation, oversized).await.is_err());

        let full: Vec<_> = (0..MAX_RECEIPTS)
            .map(|index| VerificationReceipt {
                artifact_revision: format!("fixture-{index}"),
                ..receipt.clone()
            })
            .collect();
        reopened
            .update_extension_data_for_incarnation(id, incarnation, |data| {
                data.set_extension_state(STATE_KEY, STATE_VERSION, serde_json::to_value(full)?);
                Ok(())
            })
            .await
            .unwrap()
            .unwrap();
        assert!(record(&reopened, id, incarnation, receipt.clone())
            .await
            .unwrap());
        let capped = reopened.get_session(id, false).await.unwrap();
        let retained = decode(
            capped
                .extension_data
                .get_extension_state(STATE_KEY, STATE_VERSION),
        )
        .unwrap();
        assert_eq!(retained.len(), MAX_RECEIPTS);
        assert_eq!(retained[0].artifact_revision, "fixture-1");
        assert_eq!(retained.last(), Some(&receipt));
    }
}
