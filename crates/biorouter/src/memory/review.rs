use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{ensure, Result};
use rmcp::model::Role;
use sqlx::{FromRow, Pool, Sqlite, SqliteConnection, Transaction};
use uuid::Uuid;

use super::Scope;
use crate::conversation::message::Message;
use crate::privacy::{affiliation::InstitutionId, SessionClassification};
use crate::session::{session_manager::SessionStorage, SessionManager};

#[cfg(test)]
mod tests;

const LEASE_SECONDS: i64 = 600;
const MAX_PAGE: u32 = 128;
const SCAN_PAGE_ROWS: u32 = 32;
const SCAN_PAGE_BYTES: u32 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceRevision {
    incarnation: i64,
    generation: i64,
    destructive_generation: i64,
}

impl SourceRevision {
    pub(super) fn retains(&self, captured: &Self) -> bool {
        self.incarnation == captured.incarnation
            && self.destructive_generation == captured.destructive_generation
    }
}

#[derive(Clone)]
pub struct NewDraft {
    pub fact: String,
    pub source_scope: Scope,
    pub scope: Scope,
    pub classification: SessionClassification,
    pub institution: Option<InstitutionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftState {
    Pending,
    Approving,
    Accepted,
    Dismissed,
    Revoking,
    Revoked,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub source_id: String,
    pub revision: SourceRevision,
    pub fact: String,
    pub source_scope: Scope,
    pub scope: Scope,
    pub classification: SessionClassification,
    pub institution: Option<InstitutionId>,
    pub state: DraftState,
    pub destination: Option<String>,
    pub write_id: String,
}

pub struct ScanClaim {
    source_id: String,
    revision: SourceRevision,
    token: String,
}

#[derive(Clone)]
pub struct ApprovalClaim {
    id: String,
    token: String,
    pub write_id: String,
}

async fn prepare_review_cursor(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
    // On reopen the cursor table already exists, so CREATE IF NOT EXISTS
    // can pin a read snapshot. Reserve the writer before a concurrent startup
    // can commit and make our first insert fail with SQLITE_BUSY_SNAPSHOT.
    sqlx::query("UPDATE schema_version SET version = version WHERE 0")
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS memory_review_cursor (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            source_id TEXT
        )
        "#,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn ensure_schema(pool: &Pool<Sqlite>) -> Result<()> {
    let mut tx = pool.begin().await?;
    prepare_review_cursor(&mut tx).await?;
    for statement in [
        "INSERT OR IGNORE INTO memory_review_cursor(singleton) VALUES (1)",
        r#"
        CREATE TABLE IF NOT EXISTS memory_source_versions (
            source_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            generation INTEGER NOT NULL,
            destructive_generation INTEGER NOT NULL
        )
        "#,
        r#"
        CREATE TABLE IF NOT EXISTS memory_scan_claims (
            source_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            incarnation INTEGER NOT NULL,
            generation INTEGER NOT NULL,
            token TEXT NOT NULL,
            expires_at INTEGER,
            completed INTEGER NOT NULL DEFAULT 0
        )
        "#,
        r#"
        CREATE TABLE IF NOT EXISTS memory_review_drafts (
            id TEXT PRIMARY KEY,
            source_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            incarnation INTEGER NOT NULL,
            generation INTEGER NOT NULL,
            destructive_generation INTEGER NOT NULL,
            fact TEXT NOT NULL,
            source_project BLOB NOT NULL,
            project BLOB,
            classification TEXT NOT NULL CHECK (classification IN ('public', 'private')),
            institution TEXT,
            state TEXT NOT NULL DEFAULT 'pending'
                CHECK (state IN ('pending', 'approving', 'accepted', 'dismissed', 'revoking', 'revoked')),
            destination TEXT,
            write_id TEXT NOT NULL UNIQUE,
            approval_token TEXT,
            approval_expires_at INTEGER
        )
        "#,
        "CREATE INDEX IF NOT EXISTS memory_review_by_source ON memory_review_drafts(source_id)",
        "CREATE INDEX IF NOT EXISTS memory_review_by_scope ON memory_review_drafts(state, project, id)",
        r#"
        CREATE TRIGGER IF NOT EXISTS memory_revision_append AFTER INSERT ON messages
        BEGIN
            UPDATE memory_source_versions SET generation = generation + 1
            WHERE source_id = NEW.session_id;
        END
        "#,
        r#"
        CREATE TRIGGER IF NOT EXISTS memory_revision_delete AFTER DELETE ON messages
        BEGIN
            UPDATE memory_source_versions SET generation = generation + 1,
                destructive_generation = destructive_generation + 1
            WHERE source_id = OLD.session_id;
        END
        "#,
    ] {
        sqlx::query(statement).execute(&mut *tx).await?;
    }
    ensure_revision_updates(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

// SQLite defers resolving OLD columns until an UPDATE. An earlier build
// could therefore install precise triggers on an incomplete development schema.
const COMPLETE_REVISION_COLUMNS: &str =
    "SELECT (SELECT COUNT(*) FROM pragma_table_info('messages')
             WHERE name IN ('role', 'content_json', 'metadata_json', 'created_timestamp', 'msg_uid')) = 5
        AND (SELECT COUNT(*) FROM pragma_table_info('sessions')
             WHERE name IN ('working_dir', 'session_type', 'schedule_id', 'privacy_tier',
                            'session_affiliations', 'acp_origin')) = 6";

pub(crate) async fn repair_revision_triggers_before_migrations(pool: &Pool<Sqlite>) -> Result<()> {
    let complete: bool = sqlx::query_scalar(COMPLETE_REVISION_COLUMNS)
        .fetch_one(pool)
        .await?;
    if complete {
        return Ok(());
    }
    let previous: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                        WHERE type = 'table' AND name = 'memory_source_versions')
            AND EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'trigger'
                        AND name IN ('memory_revision_edit', 'memory_revision_authority'))",
    )
    .fetch_one(pool)
    .await?;
    if previous {
        // Recheck the columns and swap both triggers under the schema writer
        // reservation before migrations can update message ids or session rows.
        ensure_schema(pool).await?;
    }
    Ok(())
}

async fn ensure_revision_updates(conn: &mut SqliteConnection) -> Result<()> {
    let complete: bool = sqlx::query_scalar(COMPLETE_REVISION_COLUMNS)
        .fetch_one(&mut *conn)
        .await?;

    let statements = if complete {
        [
            "DROP TRIGGER IF EXISTS memory_revision_legacy_edit",
            "DROP TRIGGER IF EXISTS memory_revision_legacy_authority",
            r#"
            CREATE TRIGGER IF NOT EXISTS memory_revision_edit
            AFTER UPDATE OF role, content_json, metadata_json, created_timestamp, msg_uid ON messages
            WHEN OLD.role IS NOT NEW.role OR OLD.content_json IS NOT NEW.content_json
                OR OLD.metadata_json IS NOT NEW.metadata_json OR OLD.created_timestamp IS NOT NEW.created_timestamp
                OR OLD.msg_uid IS NOT NEW.msg_uid
            BEGIN
                UPDATE memory_source_versions SET generation = generation + 1,
                    destructive_generation = destructive_generation + 1
                WHERE source_id = NEW.session_id;
            END
            "#,
            r#"
            CREATE TRIGGER IF NOT EXISTS memory_revision_authority
            AFTER UPDATE OF working_dir, session_type, schedule_id, privacy_tier, session_affiliations, acp_origin ON sessions
            WHEN OLD.working_dir IS NOT NEW.working_dir OR OLD.session_type IS NOT NEW.session_type
                OR OLD.schedule_id IS NOT NEW.schedule_id OR OLD.privacy_tier IS NOT NEW.privacy_tier
                OR OLD.session_affiliations IS NOT NEW.session_affiliations OR OLD.acp_origin IS NOT NEW.acp_origin
            BEGIN
                UPDATE memory_source_versions SET generation = generation + 1,
                    destructive_generation = destructive_generation + 1
                WHERE source_id = NEW.id;
            END
            "#,
        ]
    } else {
        [
            "DROP TRIGGER IF EXISTS memory_revision_edit",
            "DROP TRIGGER IF EXISTS memory_revision_authority",
            r#"
            CREATE TRIGGER IF NOT EXISTS memory_revision_legacy_edit AFTER UPDATE ON messages
            BEGIN
                UPDATE memory_source_versions SET generation = generation + 1,
                    destructive_generation = destructive_generation + 1
                WHERE source_id IN (OLD.session_id, NEW.session_id);
            END
            "#,
            r#"
            CREATE TRIGGER IF NOT EXISTS memory_revision_legacy_authority AFTER UPDATE ON sessions
            BEGIN
                UPDATE memory_source_versions SET generation = generation + 1,
                    destructive_generation = destructive_generation + 1
                WHERE source_id IN (OLD.id, NEW.id);
            END
            "#,
        ]
    };
    for statement in statements {
        sqlx::query(statement).execute(&mut *conn).await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct SourceRow {
    incarnation: i64,
    generation: i64,
    destructive_generation: i64,
    privacy_tier: String,
}

impl SourceRow {
    fn revision(&self) -> SourceRevision {
        SourceRevision {
            incarnation: self.incarnation,
            generation: self.generation,
            destructive_generation: self.destructive_generation,
        }
    }
}

async fn source_row(conn: &mut SqliteConnection, id: &str) -> Result<Option<SourceRow>> {
    Ok(sqlx::query_as(
        "SELECT s.incarnation, COALESCE(v.generation, 0) AS generation,
            COALESCE(v.destructive_generation, 0) AS destructive_generation, s.privacy_tier
         FROM sessions s LEFT JOIN memory_source_versions v ON v.source_id = s.id
         WHERE s.id = ? AND s.incarnation <> 0 AND s.session_type = 'user' AND s.schedule_id IS NULL",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?)
}

fn encode_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
}

fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    #[cfg(windows)]
    let path = {
        use std::os::windows::ffi::OsStringExt;
        ensure!(bytes.len() % 2 == 0, "invalid stored memory project");
        let wide: Vec<_> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        PathBuf::from(std::ffi::OsString::from_wide(&wide))
    };
    ensure!(path.is_absolute(), "invalid stored memory project");
    Ok(path)
}

#[derive(FromRow)]
struct DraftRow {
    id: String,
    source_id: String,
    incarnation: i64,
    generation: i64,
    destructive_generation: i64,
    fact: String,
    source_project: Vec<u8>,
    project: Option<Vec<u8>>,
    classification: String,
    institution: Option<String>,
    state: String,
    destination: Option<String>,
    write_id: String,
}

impl TryFrom<DraftRow> for Draft {
    type Error = anyhow::Error;

    fn try_from(row: DraftRow) -> Result<Self> {
        let state = match row.state.as_str() {
            "pending" => DraftState::Pending,
            "approving" => DraftState::Approving,
            "accepted" => DraftState::Accepted,
            "dismissed" => DraftState::Dismissed,
            "revoking" => DraftState::Revoking,
            "revoked" => DraftState::Revoked,
            _ => anyhow::bail!("invalid memory review state"),
        };
        Ok(Self {
            id: row.id,
            source_id: row.source_id,
            revision: SourceRevision {
                incarnation: row.incarnation,
                generation: row.generation,
                destructive_generation: row.destructive_generation,
            },
            fact: row.fact,
            source_scope: Scope::Project(decode_path(row.source_project)?),
            scope: match row.project {
                Some(project) => Scope::Project(decode_path(project)?),
                None => Scope::User,
            },
            classification: SessionClassification::from_stored(&row.classification),
            institution: row.institution.as_deref().map(InstitutionId::new),
            state,
            destination: row.destination,
            write_id: row.write_id,
        })
    }
}

async fn load_draft(conn: &mut SqliteConnection, id: &str) -> Result<Option<Draft>> {
    sqlx::query_as::<_, DraftRow>("SELECT * FROM memory_review_drafts WHERE id = ?")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .map(Draft::try_from)
        .transpose()
}

// Take SQLite's writer reservation before the first read. SQLx tracks this
// transaction so cancellation rolls back and never returns a locked connection.
async fn write_transaction(storage: &SessionStorage) -> Result<Transaction<'_, Sqlite>> {
    let mut tx = storage.pool().await?.begin().await?;
    sqlx::query("UPDATE memory_review_cursor SET source_id = source_id WHERE singleton = 1")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

impl SessionManager {
    pub async fn memory_source_revision(&self, id: &str) -> Result<Option<SourceRevision>> {
        let mut tx = self.storage().pool().await?.begin().await?;
        // Track mutations only after a source actually enters the review flow.
        sqlx::query(
            "INSERT OR IGNORE INTO memory_source_versions
             SELECT id, 0, 0 FROM sessions
             WHERE id = ? AND incarnation <> 0 AND session_type = 'user' AND schedule_id IS NULL",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        let revision = source_row(&mut tx, id).await?.map(|row| row.revision());
        tx.commit().await?;
        Ok(revision)
    }

    pub(super) async fn memory_scan_messages(
        &self,
        source_id: &str,
        revision: SourceRevision,
        idle_cutoff: i64,
        mut visit: impl FnMut(&Message) -> Result<bool>,
    ) -> Result<bool> {
        let mut tx = self.storage().pool().await?.begin().await?;
        if !source_row(&mut tx, source_id)
            .await?
            .is_some_and(|row| row.revision() == revision)
        {
            return Ok(false);
        }
        let recent: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM messages WHERE session_id = ?
                AND role IN ('user', 'assistant') AND created_timestamp > ?
            )",
        )
        .bind(source_id)
        .bind(idle_cutoff)
        .fetch_one(&mut *tx)
        .await?;
        if recent {
            return Ok(false);
        }

        let mut before = i64::MAX;
        'scan: loop {
            // Bound row payloads before fetching them. A row excluded by the
            // cumulative bound can still start the next page.
            let rows = sqlx::query_as::<_, (i64, String, Option<String>)>(
                "WITH page AS (
                    SELECT id, stored_bytes FROM (
                        SELECT id, length(CAST(content_json AS BLOB))
                            + COALESCE(length(CAST(metadata_json AS BLOB)), 0) AS stored_bytes
                        FROM messages
                        WHERE session_id = ?1 AND id < ?2 AND role = 'user'
                    )
                    WHERE stored_bytes <= ?3 ORDER BY id DESC LIMIT ?4
                ), sized AS (
                    SELECT id, SUM(stored_bytes) OVER (ORDER BY id DESC) AS page_bytes
                    FROM page
                )
                SELECT m.id, m.content_json, m.metadata_json
                FROM sized JOIN messages m ON m.id = sized.id
                WHERE page_bytes <= ?3 ORDER BY m.id DESC",
            )
            .bind(source_id)
            .bind(before)
            .bind(SCAN_PAGE_BYTES)
            .bind(SCAN_PAGE_ROWS)
            .fetch_all(&mut *tx)
            .await?;
            if rows.is_empty() {
                break;
            }
            for (id, content, metadata) in rows {
                before = id;
                let metadata = match metadata {
                    Some(json) => match serde_json::from_str(&json) {
                        Ok(metadata) => metadata,
                        Err(_) => continue,
                    },
                    None => Default::default(),
                };
                let mut message = Message::new(Role::User, 0, serde_json::from_str(&content)?);
                message.metadata = metadata;
                if !visit(&message)? {
                    break 'scan;
                }
            }
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn memory_scan_sources(
        &self,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM sessions WHERE id > ? AND session_type = 'user'
                AND schedule_id IS NULL ORDER BY id LIMIT ?",
        )
        .bind(after.unwrap_or_default())
        .bind(limit.min(MAX_PAGE))
        .fetch_all(self.storage().pool().await?)
        .await?)
    }

    pub async fn memory_scan_cursor(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT source_id FROM memory_review_cursor WHERE singleton = 1")
                .fetch_one(self.storage().pool().await?)
                .await?,
        )
    }

    pub async fn set_memory_scan_cursor(&self, cursor: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE memory_review_cursor SET source_id = ? WHERE singleton = 1")
            .bind(cursor)
            .execute(self.storage().pool().await?)
            .await?;
        Ok(())
    }

    pub async fn claim_memory_scan(
        &self,
        source_id: &str,
        revision: SourceRevision,
    ) -> Result<Option<ScanClaim>> {
        let mut tx = write_transaction(self.storage()).await?;
        if !source_row(&mut tx, source_id)
            .await?
            .is_some_and(|row| row.revision() == revision)
        {
            return Ok(None);
        }
        let token = Uuid::new_v4().to_string();
        let updated = sqlx::query(
            "INSERT INTO memory_scan_claims(source_id, incarnation, generation, token, expires_at)
             VALUES (?, ?, ?, ?, unixepoch() + ?)
             ON CONFLICT(source_id) DO UPDATE SET incarnation = excluded.incarnation,
                generation = excluded.generation, token = excluded.token,
                expires_at = excluded.expires_at, completed = 0
             WHERE memory_scan_claims.incarnation <> excluded.incarnation
                OR memory_scan_claims.generation <> excluded.generation
                OR (memory_scan_claims.completed = 0 AND memory_scan_claims.expires_at <= unixepoch())",
        )
        .bind(source_id)
        .bind(revision.incarnation)
        .bind(revision.generation)
        .bind(&token)
        .bind(LEASE_SECONDS)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok((updated == 1).then(|| ScanClaim {
            source_id: source_id.to_owned(),
            revision,
            token,
        }))
    }

    pub async fn release_memory_scan(&self, claim: &ScanClaim) -> Result<()> {
        sqlx::query(
            "DELETE FROM memory_scan_claims WHERE source_id = ? AND token = ? AND completed = 0",
        )
        .bind(&claim.source_id)
        .bind(&claim.token)
        .execute(self.storage().pool().await?)
        .await?;
        Ok(())
    }

    pub async fn publish_memory_scan(
        &self,
        claim: &ScanClaim,
        candidates: &[NewDraft],
    ) -> Result<bool> {
        ensure!(
            candidates.len() <= 8
                && candidates
                    .iter()
                    .map(|draft| draft.fact.chars().count())
                    .sum::<usize>()
                    <= 2_000,
            "memory draft exceeds review limit"
        );
        let mut tx = write_transaction(self.storage()).await?;
        let Some(source) = source_row(&mut tx, &claim.source_id).await? else {
            return Ok(false);
        };
        if source.revision() != claim.revision {
            return Ok(false);
        }
        let updated = sqlx::query(
            "UPDATE memory_scan_claims SET completed = 1, expires_at = NULL
             WHERE source_id = ? AND token = ? AND completed = 0 AND expires_at > unixepoch()",
        )
        .bind(&claim.source_id)
        .bind(&claim.token)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated != 1 {
            return Ok(false);
        }
        for draft in candidates {
            ensure!(
                draft.classification >= SessionClassification::from_stored(&source.privacy_tier)
                    || !crate::privacy::privacy_tiers_enabled(),
                "memory draft classification is below the source"
            );
            let Scope::Project(source_project) = &draft.source_scope else {
                anyhow::bail!("memory draft requires a source project");
            };
            ensure!(
                source_project.is_absolute() && !draft.fact.trim().is_empty(),
                "invalid memory draft"
            );
            let project = match &draft.scope {
                Scope::Project(project) => {
                    ensure!(
                        project == source_project,
                        "memory draft project differs from source project"
                    );
                    Some(encode_path(project))
                }
                Scope::User => None,
            };
            let id = Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO memory_review_drafts
                   (id, source_id, incarnation, generation, destructive_generation, fact,
                    source_project, project, classification, institution, write_id)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&claim.source_id)
            .bind(claim.revision.incarnation)
            .bind(claim.revision.generation)
            .bind(claim.revision.destructive_generation)
            .bind(&draft.fact)
            .bind(encode_path(source_project))
            .bind(project)
            .bind(draft.classification.as_sql())
            .bind(draft.institution.map(|id| id.as_str()))
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn memory_draft(&self, id: &str) -> Result<Option<Draft>> {
        let mut conn = self.storage().pool().await?.acquire().await?;
        load_draft(&mut conn, id).await
    }

    pub async fn memory_drafts(&self, after: Option<&str>, limit: u32) -> Result<Vec<Draft>> {
        let mut tx = self.storage().pool().await?.begin().await?;
        // Approval holds the writer reservation through the Knowledge write and
        // ledger commit. A lease expiring during that write cannot reopen it.
        sqlx::query(
            "UPDATE memory_review_drafts
             SET state = 'pending', approval_token = NULL, approval_expires_at = NULL
             WHERE state = 'approving' AND approval_expires_at <= unixepoch()",
        )
        .execute(&mut *tx)
        .await?;

        let rows = sqlx::query_as::<_, DraftRow>(
            "SELECT d.* FROM memory_review_drafts d JOIN sessions s
                ON s.id = d.source_id AND s.incarnation = d.incarnation
             LEFT JOIN memory_source_versions v ON v.source_id = d.source_id
             WHERE d.id > ? AND (
                (d.state = 'pending' AND d.generation = COALESCE(v.generation, 0))
                OR d.state IN ('accepted', 'revoking')
             ) ORDER BY d.id LIMIT ?",
        )
        .bind(after.unwrap_or_default())
        .bind(limit.min(MAX_PAGE))
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        rows.into_iter().map(Draft::try_from).collect()
    }

    pub async fn list_approved_memories(
        &self,
        project: Option<&Scope>,
        limit: u32,
    ) -> Result<Vec<Draft>> {
        let project = match project {
            Some(Scope::Project(path)) => Some(encode_path(path)),
            _ => None,
        };
        let rows = sqlx::query_as::<_, DraftRow>(
            "SELECT d.* FROM memory_review_drafts d JOIN sessions s
                ON s.id = d.source_id AND s.incarnation = d.incarnation
             LEFT JOIN memory_source_versions v ON v.source_id = d.source_id
             WHERE d.state = 'accepted' AND (d.project IS NULL OR d.project = ?)
                AND d.destructive_generation = COALESCE(v.destructive_generation, 0)
             ORDER BY d.id LIMIT ?",
        )
        .bind(project)
        .bind(limit.min(MAX_PAGE))
        .fetch_all(self.storage().pool().await?)
        .await?;
        rows.into_iter().map(Draft::try_from).collect()
    }

    pub async fn claim_memory_approval(
        &self,
        draft: &Draft,
        destination: &str,
    ) -> Result<Option<ApprovalClaim>> {
        let expected = match draft.scope {
            Scope::Project(_) => "project",
            Scope::User => "preferences",
        };
        if destination != expected {
            return Ok(None);
        }
        let mut tx = write_transaction(self.storage()).await?;
        if load_draft(&mut tx, &draft.id).await?.as_ref() != Some(draft)
            || !source_row(&mut tx, &draft.source_id)
                .await?
                .is_some_and(|row| row.revision() == draft.revision)
        {
            return Ok(None);
        }
        let token = Uuid::new_v4().to_string();
        let updated = sqlx::query(
            "UPDATE memory_review_drafts SET state = 'approving', destination = ?,
                    approval_token = ?, approval_expires_at = unixepoch() + ?
             WHERE id = ? AND (destination IS NULL OR destination = ?)
                AND (state = 'pending' OR (state = 'approving' AND approval_expires_at <= unixepoch()))",
        )
        .bind(destination)
        .bind(&token)
        .bind(LEASE_SECONDS)
        .bind(&draft.id)
        .bind(destination)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok((updated == 1).then(|| ApprovalClaim {
            id: draft.id.clone(),
            token,
            write_id: draft.write_id.clone(),
        }))
    }

    pub async fn commit_memory_approval(
        &self,
        claim: &ApprovalClaim,
        write: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<bool> {
        let storage = Arc::clone(self.storage());
        let claim = claim.clone();
        // Once started, the local classified writer and its reservation finish
        // together even if the review request disconnects.
        tokio::spawn(async move {
            let mut tx = write_transaction(&storage).await?;
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM memory_review_drafts d JOIN sessions s
                        ON s.id = d.source_id AND s.incarnation = d.incarnation
                    LEFT JOIN memory_source_versions v ON v.source_id = d.source_id
                    WHERE d.id = ? AND d.approval_token = ? AND d.state = 'approving'
                        AND d.approval_expires_at > unixepoch()
                        AND d.generation = COALESCE(v.generation, 0)
                 )",
            )
            .bind(&claim.id)
            .bind(&claim.token)
            .fetch_one(&mut *tx)
            .await?;
            if !active {
                return Ok(false);
            }
            tokio::task::spawn_blocking(write).await??;
            sqlx::query(
                "UPDATE memory_review_drafts SET state = 'accepted',
                    approval_token = NULL, approval_expires_at = NULL WHERE id = ?",
            )
            .bind(&claim.id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(true)
        })
        .await?
    }

    pub async fn dismiss_memory_draft(&self, draft: &Draft) -> Result<bool> {
        let mut tx = write_transaction(self.storage()).await?;
        if load_draft(&mut tx, &draft.id).await?.as_ref() != Some(draft) {
            return Ok(false);
        }
        let result = sqlx::query(
            "UPDATE memory_review_drafts SET state = 'dismissed', fact = ''
             WHERE id = ? AND state = 'pending'",
        )
        .bind(&draft.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn revoke_memory(&self, draft: &Draft) -> Result<Option<String>> {
        let mut tx = write_transaction(self.storage()).await?;
        if load_draft(&mut tx, &draft.id).await?.as_ref() != Some(draft) {
            return Ok(None);
        }
        let result = sqlx::query(
            "UPDATE memory_review_drafts SET state = 'revoking'
             WHERE id = ? AND state IN ('accepted', 'revoking')",
        )
        .bind(&draft.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((result.rows_affected() == 1).then(|| draft.write_id.clone()))
    }

    pub async fn finish_memory_revocation(&self, draft: &Draft) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE memory_review_drafts SET state = 'revoked', fact = ''
             WHERE id = ? AND write_id = ? AND state IN ('revoking', 'revoked')",
        )
        .bind(&draft.id)
        .bind(&draft.write_id)
        .execute(self.storage().pool().await?)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}
