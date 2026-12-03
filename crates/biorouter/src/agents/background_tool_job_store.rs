use anyhow::{ensure, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::privacy::affiliation::InstitutionId;
use crate::session::SessionManager;

const MAX_ROWS: i64 = 4096;
const MAX_TOOL_NAME_BYTES: usize = 256;
pub(crate) const MAX_JOB_RESULT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    TimedOut,
}

impl JobState {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::TimedOut => "timed_out",
        }
    }

    pub(crate) fn from_key(key: &str) -> Result<Self> {
        Ok(match key {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "timed_out" => Self::TimedOut,
            _ => anyhow::bail!("Invalid stored background tool job state"),
        })
    }

    fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }

    pub(crate) fn summary(self) -> &'static str {
        match self {
            Self::Queued => "Tool job queued",
            Self::Running => "Tool job running",
            Self::Succeeded => "Tool job completed",
            Self::Failed => "Tool job failed",
            Self::Cancelled => "Tool job cancelled",
            Self::Interrupted => "Tool job interrupted",
            Self::TimedOut => "Tool job timed out",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobReach {
    Unenforced,
    Public,
    PrivateLocal,
    PrivateInstitutions(Vec<InstitutionId>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredAdmission {
    Bound {
        reach: JobReach,
        fingerprint: String,
    },
    Legacy(JobReach),
}

#[derive(Debug)]
pub(crate) struct BackgroundToolJob {
    pub id: Uuid,
    pub tool_name: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub state: JobState,
    pub reach: JobReach,
    pub fingerprint: Option<String>,
    pub process_incarnation: Uuid,
    pub result: Option<Value>,
}

#[derive(Clone)]
pub(crate) struct BackgroundToolJobStore {
    pool: SqlitePool,
    process_incarnation: Uuid,
}

impl BackgroundToolJobStore {
    pub(crate) async fn new(sessions: &SessionManager, process_incarnation: Uuid) -> Result<Self> {
        let pool = sessions.storage().pool().await?.clone();
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS background_tool_jobs (
                id TEXT NOT NULL PRIMARY KEY,
                chat_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                session_incarnation INTEGER NOT NULL CHECK (session_incarnation != 0),
                process_incarnation TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                state TEXT NOT NULL CHECK (
                    state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted', 'timed_out')
                ),
                reach_json TEXT NOT NULL,
                result_json TEXT CHECK (result_json IS NULL OR state = 'succeeded')
            )",
        )
        .execute(&pool)
        .await?;
        Ok(Self {
            pool,
            process_incarnation,
        })
    }

    /// Returns false for an unknown owner or a duplicate ID. At capacity, the
    /// oldest terminal record expires. Admission fails when all retained jobs are active.
    pub(crate) async fn insert_queued(
        &self,
        chat_id: &str,
        session_incarnation: i64,
        id: Uuid,
        tool_name: &str,
        reach: &JobReach,
        fingerprint: Option<&str>,
    ) -> Result<bool> {
        ensure!(
            !tool_name.is_empty()
                && tool_name.len() <= MAX_TOOL_NAME_BYTES
                && !tool_name.chars().any(char::is_control),
            "Invalid background tool name"
        );

        let admission = match fingerprint {
            Some(fingerprint) => {
                serde_json::json!({ "reach": reach, "fingerprint": fingerprint }).to_string()
            }
            None => serde_json::to_string(reach)?,
        };
        let mut tx = self.pool.begin().await?;
        let inserted = sqlx::query(
            "INSERT INTO background_tool_jobs
                (id, chat_id, session_incarnation, process_incarnation, tool_name,
                 created_at_ms, updated_at_ms, state, reach_json)
             SELECT ?1, id, incarnation, ?2, ?3, ?4, ?4, 'queued', ?7
             FROM sessions WHERE id = ?5 AND incarnation = ?6 AND incarnation != 0
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(id.to_string())
        .bind(self.process_incarnation.to_string())
        .bind(tool_name)
        .bind(Utc::now().timestamp_millis())
        .bind(chat_id)
        .bind(session_incarnation)
        .bind(admission)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;

        if inserted {
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM background_tool_jobs")
                .fetch_one(&mut *tx)
                .await?;
            if count > MAX_ROWS {
                let retired = sqlx::query(
                    "DELETE FROM background_tool_jobs WHERE id = (
                        SELECT id FROM background_tool_jobs WHERE state NOT IN ('queued', 'running')
                        ORDER BY updated_at_ms, id LIMIT 1
                    )",
                )
                .execute(&mut *tx)
                .await?;
                if retired.rows_affected() == 0 {
                    tx.rollback().await?;
                    anyhow::bail!("Background tool job store is at capacity");
                }
            }
        }

        tx.commit().await?;
        Ok(inserted)
    }

    /// The host must sanitize the result before passing it here. Only successful
    /// completions accept a result. Stale state or ownership returns false.
    pub(crate) async fn transition(
        &self,
        chat_id: &str,
        session_incarnation: i64,
        id: Uuid,
        expected: JobState,
        next: JobState,
        result: Option<&Value>,
    ) -> Result<bool> {
        if expected.is_terminal()
            || !(next.is_terminal() || (expected == JobState::Queued && next == JobState::Running))
        {
            return Ok(false);
        }
        ensure!(
            result.is_none() || next == JobState::Succeeded,
            "Only a successful background tool job can store a result"
        );
        let result = result.map(serde_json::to_string).transpose()?;
        ensure!(
            result
                .as_ref()
                .is_none_or(|json| json.len() <= MAX_JOB_RESULT_BYTES),
            "Background tool job result exceeds the durable result budget"
        );

        let updated = sqlx::query(
            "UPDATE background_tool_jobs
             SET state = ?1, updated_at_ms = MAX(updated_at_ms, ?2), result_json = ?3
             WHERE id = ?4 AND chat_id = ?5 AND session_incarnation = ?6
               AND process_incarnation = ?7 AND state = ?8
               AND EXISTS (SELECT 1 FROM sessions WHERE id = ?5 AND incarnation = ?6)",
        )
        .bind(next.key())
        .bind(Utc::now().timestamp_millis())
        .bind(result)
        .bind(id.to_string())
        .bind(chat_id)
        .bind(session_incarnation)
        .bind(self.process_incarnation.to_string())
        .bind(expected.key())
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected() == 1)
    }

    pub(crate) async fn get(
        &self,
        chat_id: &str,
        session_incarnation: i64,
        id: Uuid,
    ) -> Result<Option<BackgroundToolJob>> {
        let row = sqlx::query(
            "SELECT tool_name, created_at_ms, updated_at_ms, state, result_json,
                    reach_json, process_incarnation
             FROM background_tool_jobs
             JOIN sessions ON sessions.id = chat_id AND sessions.incarnation = session_incarnation
             WHERE background_tool_jobs.id = ? AND chat_id = ? AND session_incarnation = ?",
        )
        .bind(id.to_string())
        .bind(chat_id)
        .bind(session_incarnation)
        .fetch_optional(&self.pool)
        .await?;

        row.map(|row| {
            let result: Option<&str> = row.try_get("result_json")?;
            let (reach, fingerprint) = match serde_json::from_str(row.try_get("reach_json")?)? {
                StoredAdmission::Bound { reach, fingerprint } => (reach, Some(fingerprint)),
                StoredAdmission::Legacy(reach) => (reach, None),
            };
            Ok(BackgroundToolJob {
                id,
                tool_name: row.try_get("tool_name")?,
                created_at_ms: row.try_get("created_at_ms")?,
                updated_at_ms: row.try_get("updated_at_ms")?,
                state: JobState::from_key(row.try_get("state")?)?,
                reach,
                fingerprint,
                process_incarnation: Uuid::parse_str(row.try_get("process_incarnation")?)?,
                result: result.map(serde_json::from_str).transpose()?,
            })
        })
        .transpose()
    }

    /// The host must confirm this exact process incarnation is dead before reconciliation.
    pub(crate) async fn reconcile_orphaned(
        &self,
        orphaned_process_incarnation: Uuid,
    ) -> Result<u64> {
        ensure!(
            orphaned_process_incarnation != self.process_incarnation,
            "Cannot reconcile the current background tool job process"
        );
        let updated = sqlx::query(
            "UPDATE background_tool_jobs
             SET state = 'interrupted', updated_at_ms = MAX(updated_at_ms, ?)
             WHERE process_incarnation = ? AND state IN ('queued', 'running')",
        )
        .bind(Utc::now().timestamp_millis())
        .bind(orphaned_process_incarnation.to_string())
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionType;
    use serde_json::json;
    use std::path::Path;

    async fn create_chat(sessions: &SessionManager, working_dir: &Path) -> (String, i64) {
        let chat = sessions
            .create_session(
                working_dir.into(),
                "Background jobs".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let incarnation = sessions
            .session_incarnation(&chat.id)
            .await
            .unwrap()
            .unwrap();
        (chat.id, incarnation)
    }

    #[tokio::test]
    async fn scope_rejects_wrong_chat_and_recreated_chat() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let sessions = SessionManager::new(dir.path().into());
        let (chat, incarnation) = create_chat(&sessions, dir.path()).await;
        let (other, other_incarnation) = create_chat(&sessions, dir.path()).await;
        let jobs = BackgroundToolJobStore::new(&sessions, Uuid::new_v4()).await?;
        let id = Uuid::new_v4();
        let unknown = Uuid::new_v4();
        assert!(
            !jobs
                .insert_queued(&chat, 0, unknown, "lookup", &JobReach::Public, None)
                .await?
        );
        assert!(
            jobs.insert_queued(&chat, incarnation, id, "lookup", &JobReach::Public, None)
                .await?
        );
        assert!(jobs.get(&other, other_incarnation, id).await?.is_none());
        assert!(jobs.get(&other, incarnation, id).await?.is_none());
        assert!(
            !jobs
                .transition(
                    &other,
                    other_incarnation,
                    id,
                    JobState::Queued,
                    JobState::Running,
                    None
                )
                .await?
        );

        let replacement = if incarnation == 1 { 2 } else { 1 };
        let mut tx = jobs.pool.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(&chat)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO sessions (id, working_dir, incarnation) VALUES (?, '.', ?)")
            .bind(&chat)
            .bind(replacement)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        assert_eq!(
            sessions.session_incarnation(&chat).await?,
            Some(replacement)
        );
        assert!(jobs.get(&chat, incarnation, id).await?.is_none());
        assert!(jobs.get(&chat, replacement, id).await?.is_none());
        assert!(
            !jobs
                .insert_queued(
                    &chat,
                    incarnation,
                    unknown,
                    "lookup",
                    &JobReach::Public,
                    None
                )
                .await?
        );
        assert!(
            jobs.insert_queued(
                &chat,
                replacement,
                unknown,
                "lookup",
                &JobReach::Public,
                None
            )
            .await?
        );
        Ok(())
    }

    #[tokio::test]
    async fn restart_preserves_terminal_result_and_interrupts_only_the_orphaned_process(
    ) -> Result<()> {
        use JobState::*;

        let dir = tempfile::tempdir()?;
        let sessions = SessionManager::new(dir.path().into());
        let (chat, incarnation) = create_chat(&sessions, dir.path()).await;
        let dead_process = Uuid::new_v4();
        let old = BackgroundToolJobStore::new(&sessions, dead_process).await?;
        let live = BackgroundToolJobStore::new(&sessions, Uuid::new_v4()).await?;
        let [queued, running, completed, live_job] = std::array::from_fn(|_| Uuid::new_v4());

        for id in [queued, running, completed] {
            assert!(
                old.insert_queued(&chat, incarnation, id, "lookup", &JobReach::Public, None)
                    .await?
            );
        }
        assert!(
            live.insert_queued(
                &chat,
                incarnation,
                live_job,
                "lookup",
                &JobReach::Public,
                None
            )
            .await?
        );
        assert!(
            old.transition(&chat, incarnation, running, Queued, Running, None)
                .await?
        );
        let result = json!({"summary": "Found two entries"});
        assert!(
            old.transition(
                &chat,
                incarnation,
                completed,
                Queued,
                Succeeded,
                Some(&result)
            )
            .await?
        );
        let finished = old.get(&chat, incarnation, completed).await?.unwrap();
        drop(old);
        drop(sessions);

        let reopened = SessionManager::new(dir.path().into());
        let jobs = BackgroundToolJobStore::new(&reopened, Uuid::new_v4()).await?;
        assert!(
            !jobs
                .transition(&chat, incarnation, live_job, Queued, Running, None)
                .await?
        );
        assert_eq!(jobs.reconcile_orphaned(dead_process).await?, 2);
        assert_eq!(jobs.reconcile_orphaned(dead_process).await?, 0);
        for id in [queued, running] {
            let job = jobs.get(&chat, incarnation, id).await?.unwrap();
            assert_eq!(job.state, Interrupted);
            assert!(job.result.is_none());
        }
        assert_eq!(
            jobs.get(&chat, incarnation, live_job).await?.unwrap().state,
            Queued
        );
        let completed = jobs.get(&chat, incarnation, completed).await?.unwrap();
        assert_eq!(completed.state, Succeeded);
        assert_eq!(completed.result, Some(result));
        assert_eq!(completed.updated_at_ms, finished.updated_at_ms);
        assert_eq!(completed.tool_name, "lookup");
        assert!(
            live.transition(&chat, incarnation, live_job, Queued, Running, None)
                .await?
        );
        Ok(())
    }

    #[tokio::test]
    async fn transitions_are_conditional_and_monotonic() -> Result<()> {
        use JobState::*;

        let dir = tempfile::tempdir()?;
        let sessions = SessionManager::new(dir.path().into());
        let (chat, incarnation) = create_chat(&sessions, dir.path()).await;
        let jobs = BackgroundToolJobStore::new(&sessions, Uuid::new_v4()).await?;
        let id = Uuid::new_v4();
        assert!(
            jobs.insert_queued(&chat, incarnation, id, "lookup", &JobReach::Public, None)
                .await?
        );
        assert!(
            !jobs
                .insert_queued(
                    &chat,
                    incarnation,
                    id,
                    "replacement",
                    &JobReach::Public,
                    None
                )
                .await?
        );
        let queued = jobs.get(&chat, incarnation, id).await?.unwrap();

        assert!(
            !jobs
                .transition(&chat, incarnation, id, Running, Succeeded, None)
                .await?
        );
        assert!(
            jobs.transition(&chat, incarnation, id, Queued, Running, None)
                .await?
        );
        assert!(
            !jobs
                .transition(&chat, incarnation, id, Queued, Cancelled, None)
                .await?
        );
        assert!(
            !jobs
                .transition(&chat, incarnation, id, Running, Queued, None)
                .await?
        );
        let oversized_result = json!("x".repeat(MAX_JOB_RESULT_BYTES));
        assert!(jobs
            .transition(
                &chat,
                incarnation,
                id,
                Running,
                Succeeded,
                Some(&oversized_result)
            )
            .await
            .is_err());
        assert!(
            jobs.transition(&chat, incarnation, id, Running, Failed, None)
                .await?
        );
        assert!(
            !jobs
                .transition(&chat, incarnation, id, Failed, Succeeded, None)
                .await?
        );
        assert!(
            !jobs
                .transition(&chat, incarnation, id, Running, Interrupted, None)
                .await?
        );
        let failed = jobs.get(&chat, incarnation, id).await?.unwrap();
        assert_eq!(failed.id, id);
        assert_eq!(failed.tool_name, "lookup");
        assert_eq!(failed.state, Failed);
        assert_eq!(failed.state.summary(), "Tool job failed");
        assert_eq!(failed.created_at_ms, queued.created_at_ms);
        assert!(failed.updated_at_ms >= queued.updated_at_ms);
        Ok(())
    }
}
