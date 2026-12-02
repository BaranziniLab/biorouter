use crate::session::{Session, SessionManager};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const STATE_KEY: &str = "verification_receipts";
const STATE_VERSION: &str = "v1";
const MAX_RECEIPTS: usize = 32;
const MAX_RECEIPT_BYTES: usize = 4 * 1024;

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
                    existing.passed == receipt.passed,
                    "source calls already have a different verdict for this check"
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
