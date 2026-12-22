use super::*;
use crate::{conversation::message::Message, session::SessionType};
use tempfile::TempDir;

const FACT: &str = "Synthetic review-only preference";

async fn fixture() -> (TempDir, SessionManager, String, NewDraft) {
    let dir = TempDir::new().unwrap();
    let sm = SessionManager::new(dir.path().to_owned());
    let id = sm
        .create_session(
            dir.path().to_owned(),
            "memory test".to_owned(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    sm.add_message(&id, &Message::user().with_text("source"))
        .await
        .unwrap();
    let scope = Scope::project(dir.path()).unwrap();
    let draft = NewDraft {
        fact: FACT.to_owned(),
        source_scope: scope.clone(),
        scope,
        classification: SessionClassification::Public,
        institution: None,
    };
    (dir, sm, id, draft)
}

async fn publish(sm: &SessionManager, id: &str, draft: NewDraft) -> Draft {
    let revision = sm.memory_source_revision(id).await.unwrap().unwrap();
    let claim = sm.claim_memory_scan(id, revision).await.unwrap().unwrap();
    assert!(sm.publish_memory_scan(&claim, &[draft]).await.unwrap());
    sm.memory_drafts(None, 10).await.unwrap().remove(0)
}

#[tokio::test]
async fn schema_start_reserves_the_writer_before_reading_an_existing_cursor() -> Result<()> {
    use sqlx::{ConnectOptions, Connection};

    let dir = TempDir::new()?;
    let sm = SessionManager::new(dir.path().to_owned());
    let options = sm.storage().pool().await?.connect_options();
    let mut opener = options.connect().await?;
    let mut other = options
        .as_ref()
        .clone()
        .busy_timeout(std::time::Duration::ZERO)
        .connect()
        .await?;
    for conn in [&mut opener, &mut other] {
        let rows = sqlx::query_scalar::<_, i64>("SELECT singleton FROM memory_review_cursor")
            .fetch_all(conn)
            .await?;
        assert_eq!(rows, [1]);
    }

    let mut tx = opener.begin().await?;
    prepare_review_cursor(&mut tx).await?;
    let attempt = sqlx::query("BEGIN IMMEDIATE").execute(&mut other).await;
    if attempt.is_ok() {
        sqlx::query("ROLLBACK").execute(&mut other).await?;
    }
    tx.rollback().await?;

    let error = attempt.expect_err("a second writer slipped into memory schema setup");
    let db = error.as_database_error().expect("SQLite lock error");
    assert_eq!(db.code().as_deref(), Some("5"), "{error}");

    // The same connection can write as soon as setup releases its reservation.
    sqlx::query("BEGIN IMMEDIATE").execute(&mut other).await?;
    sqlx::query("ROLLBACK").execute(&mut other).await?;
    Ok(())
}

#[tokio::test]
async fn the_same_revision_has_one_producer_and_pending_stays_private() {
    let (_dir, sm, id, draft) = fixture().await;
    let revision = sm.memory_source_revision(&id).await.unwrap().unwrap();
    let (first, second) = tokio::join!(
        sm.claim_memory_scan(&id, revision),
        sm.claim_memory_scan(&id, revision)
    );
    let mut claims = [first.unwrap(), second.unwrap()].into_iter().flatten();
    let claim = claims.next().unwrap();
    assert!(claims.next().is_none());
    assert!(sm
        .publish_memory_scan(&claim, std::slice::from_ref(&draft))
        .await
        .unwrap());
    assert!(sm.claim_memory_scan(&id, revision).await.unwrap().is_none());
    assert_eq!(sm.memory_drafts(None, 10).await.unwrap().len(), 1);
    assert!(sm
        .list_approved_memories(Some(&draft.scope), 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!sm.export_session(&id).await.unwrap().contains(FACT));
}

#[tokio::test]
async fn an_append_between_review_claim_and_write_prevents_the_write() {
    let (_dir, sm, id, draft) = fixture().await;
    let draft = publish(&sm, &id, draft).await;
    let claim = sm
        .claim_memory_approval(&draft, "project")
        .await
        .unwrap()
        .unwrap();
    sm.add_message(&id, &Message::user().with_text("later"))
        .await
        .unwrap();
    assert!(!sm
        .commit_memory_approval(&claim, || panic!("stale write"))
        .await
        .unwrap());
    assert!(sm.memory_drafts(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn one_reviewer_writes_and_only_the_exact_project_can_read() {
    let (_dir, sm, id, draft) = fixture().await;
    let draft = publish(&sm, &id, draft).await;
    assert!(sm
        .claim_memory_approval(&draft, "preferences")
        .await
        .unwrap()
        .is_none());
    let (first, second) = tokio::join!(
        sm.claim_memory_approval(&draft, "project"),
        sm.claim_memory_approval(&draft, "project")
    );
    let mut claims = [first.unwrap(), second.unwrap()].into_iter().flatten();
    let claim = claims.next().unwrap();
    assert!(claims.next().is_none());
    assert!(sm.commit_memory_approval(&claim, || Ok(())).await.unwrap());
    sm.add_message(&id, &Message::user().with_text("later"))
        .await
        .unwrap();
    let current = sm.memory_source_revision(&id).await.unwrap().unwrap();
    assert_ne!(current, draft.revision);
    assert!(current.retains(&draft.revision));
    assert_eq!(
        sm.list_approved_memories(Some(&draft.scope), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(sm
        .list_approved_memories(None, 10)
        .await
        .unwrap()
        .is_empty());
    sm.delete_session(&id).await.unwrap();
    assert!(sm.memory_draft(&draft.id).await.unwrap().is_none());
}

#[tokio::test]
async fn edited_message_metadata_invalidates_an_accepted_revision() {
    let (_dir, sm, id, draft) = fixture().await;
    let draft = publish(&sm, &id, draft).await;
    let claim = sm
        .claim_memory_approval(&draft, "project")
        .await
        .unwrap()
        .unwrap();
    assert!(sm.commit_memory_approval(&claim, || Ok(())).await.unwrap());
    sqlx::query("UPDATE messages SET metadata_json = NULL WHERE session_id = ?")
        .bind(&id)
        .execute(sm.storage().pool().await.unwrap())
        .await
        .unwrap();
    let current = sm.memory_source_revision(&id).await.unwrap().unwrap();
    assert!(!current.retains(&draft.revision));
    assert!(sm
        .list_approved_memories(Some(&draft.scope), 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn approval_recovery_reuses_write_identity_and_rejects_expired_owner() {
    let (_dir, sm, id, candidate) = fixture().await;
    let draft = publish(&sm, &id, candidate).await;
    let old = sm
        .claim_memory_approval(&draft, "project")
        .await
        .unwrap()
        .unwrap();
    assert!(sm.memory_drafts(None, 10).await.unwrap().is_empty());
    expire_approval(&sm, &draft.id).await;
    let current = sm.memory_drafts(None, 10).await.unwrap().remove(0);
    assert_eq!(current.state, DraftState::Pending);
    let retry = sm
        .claim_memory_approval(&current, "project")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.write_id, retry.write_id);
    assert!(!sm
        .commit_memory_approval(&old, || panic!("expired approval wrote"))
        .await
        .unwrap());
    assert!(sm.commit_memory_approval(&retry, || Ok(())).await.unwrap());
}

#[tokio::test]
async fn a_relisted_expired_approval_can_be_dismissed() {
    let (_dir, sm, id, candidate) = fixture().await;
    let draft = publish(&sm, &id, candidate).await;
    let old = sm
        .claim_memory_approval(&draft, "project")
        .await
        .unwrap()
        .unwrap();
    expire_approval(&sm, &draft.id).await;
    let current = sm.memory_drafts(None, 10).await.unwrap().remove(0);
    assert_eq!(current.state, DraftState::Pending);
    assert!(sm.dismiss_memory_draft(&current).await.unwrap());
    assert!(sm.memory_drafts(None, 10).await.unwrap().is_empty());
    assert!(!sm
        .commit_memory_approval(&old, || panic!("dismissed approval wrote"))
        .await
        .unwrap());
}

async fn expire_approval(sm: &SessionManager, id: &str) {
    sqlx::query("UPDATE memory_review_drafts SET approval_expires_at = 0 WHERE id = ?")
        .bind(id)
        .execute(sm.storage().pool().await.unwrap())
        .await
        .unwrap();
}
