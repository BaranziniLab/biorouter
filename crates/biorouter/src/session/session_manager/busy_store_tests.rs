//! A write that failed must leave nothing behind: not its row, and not the
//! store's write lock.
//!
//! Two faults broke that. sqlx-sqlite before 0.8.4 ran a failed statement once
//! more on its worker thread after telling the caller it had failed, so a write
//! reported as busy could still be stored, and a hand-written `BEGIN IMMEDIATE`
//! could take the write lock on a connection sqlx believed idle. And a
//! hand-written `BEGIN` stays open when the future that sent it is dropped. In
//! both cases the pool got the connection back still holding the lock, and every
//! Biorouter process answered "database is locked" until that one quit.
//!
//! A full disk was a third way there. SQLite ends the transaction by itself, sqlx
//! goes on counting it as open, and from the next one on that connection its
//! commits commit nothing: messages the app reported as saved were lost, and the
//! lock was kept. `SessionStorage::fit_for_reuse` puts such a connection right.
//!
//! No test here depends on speed: another connection holds the lock until the
//! write under test has reported its failure, then lets go while the second
//! attempt, if there is one, is still waiting.

use super::*;
use sqlx::{Connection, SqliteConnection};
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

fn db_path(dir: &Path) -> PathBuf {
    dir.join(SESSIONS_FOLDER).join(DB_NAME)
}

/// The production manager, waiting one second for the write lock instead of five.
fn manager(dir: &Path) -> SessionManager {
    let sm = SessionManager::new(dir.to_path_buf());
    let pool = &sm.storage().pool;
    let options = pool.connect_options().as_ref().clone();
    pool.set_connect_options(options.busy_timeout(Duration::from_secs(1)));
    sm
}

/// A store holding one empty chat, closed again.
async fn seeded() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let sm = SessionManager::new(dir.path().to_path_buf());
    let id = sm
        .create_session(
            dir.path().to_path_buf(),
            "synthetic".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    sm.close().await;
    (dir, id)
}

/// Another Biorouter process, as far as SQLite can tell.
async fn another_process(dir: &Path) -> SqliteConnection {
    let options = SqliteConnectOptions::new()
        .filename(db_path(dir))
        .busy_timeout(Duration::from_secs(5));
    SqliteConnection::connect_with(&options).await.unwrap()
}

async fn can_write(connection: &mut SqliteConnection) -> std::result::Result<(), sqlx::Error> {
    sqlx::query("UPDATE sessions SET name = name")
        .execute(connection)
        .await
        .map(|_| ())
}

/// Wait until every connection is back in the pool. A connection goes back only
/// after its worker has finished all it was given, a second attempt included.
async fn settled(pool: &Pool<Sqlite>) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while pool.num_idle() != pool.size() as usize {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("a connection never came back to the pool");
}

const BUSY: i32 = 5;
const FULL: i32 = 13;

fn assert_code(error: &anyhow::Error, expected: i32) {
    let code = error.chain().find_map(|cause| {
        let error = cause.downcast_ref::<sqlx::Error>()?.as_database_error()?;
        error.code()?.parse::<i32>().ok()
    });
    assert_eq!(code.map(|code| code & 0xff), Some(expected), "{error:#}");
}

/// Let the store grow to `pages` at most on every connection the pool has or
/// opens. A store that may not grow answers as one on a full disk does. SQLite
/// never goes below the size the store has, so 1 leaves no room at all.
async fn room(pool: &Pool<Sqlite>, pages: i64) {
    let options = pool.connect_options().as_ref().clone();
    pool.set_connect_options(options.pragma("max_page_count", pages.to_string()));
    let mut idle = Vec::new();
    while let Some(mut connection) = pool.try_acquire() {
        sqlx::query(&format!("PRAGMA max_page_count = {pages}"))
            .execute(&mut *connection)
            .await
            .unwrap();
        idle.push(connection);
    }
    drop(idle);
    settled(pool).await;
}

const PLENTY: i64 = 1_000_000;

#[tokio::test]
async fn an_open_that_found_the_store_busy_does_not_keep_the_write_lock() {
    let (dir, id) = seeded().await;
    let mut other = another_process(dir.path()).await;
    let mut held = other.begin().await.unwrap();
    can_write(&mut held).await.unwrap();

    let sm = manager(dir.path());
    let error = sm
        .list_sessions()
        .await
        .expect_err("the store opened while another process held its write lock");
    assert_code(&error, BUSY);
    held.rollback().await.unwrap();
    settled(&sm.storage().pool).await;

    can_write(&mut other)
        .await
        .expect("the failed open went on holding the write lock");
    // The same manager opens the store now, and what it saves is really saved.
    sm.add_message(&id, &Message::user().with_text("typed once"))
        .await
        .expect("the store did not recover when the other process let go");
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE session_id = ?")
        .bind(&id)
        .fetch_one(&mut other)
        .await
        .unwrap();
    assert_eq!(stored, 1);
    sm.close().await;
}

#[tokio::test]
async fn a_write_reported_busy_is_not_stored_later() {
    let (dir, id) = seeded().await;
    let sm = manager(dir.path());
    sm.list_sessions().await.unwrap();
    let checkpoint = crate::checkpoint::CheckpointRecord {
        id: "cp-busy".to_string(),
        session_id: id.clone(),
        turn_index: 1,
        anchor_ts: 0,
        kind: crate::checkpoint::CheckpointKind::PostStep,
        commit_sha: "commit".to_string(),
        tree_sha: "tree".to_string(),
        changed_paths: vec![],
        created_at: "2026-01-01T00:00:00Z".to_string(),
    };

    let mut other = another_process(dir.path()).await;
    let mut held = other.begin().await.unwrap();
    can_write(&mut held).await.unwrap();
    let error = sm
        .insert_checkpoint(&checkpoint)
        .await
        .expect_err("the write went through another process's write lock");
    assert_code(&error, BUSY);
    held.rollback().await.unwrap();
    settled(&sm.storage().pool).await;

    assert_eq!(
        sm.list_checkpoints(&id).await.unwrap().len(),
        0,
        "a write its caller was told had failed is in the store"
    );
    sm.insert_checkpoint(&checkpoint)
        .await
        .expect("the retry of a write that never happened");
    assert_eq!(sm.list_checkpoints(&id).await.unwrap().len(), 1);
    sm.close().await;
}

/// Refuse every commit on the connections the pool has, or stop refusing them. A
/// disk that fills up during a commit ends the same way: the commit is an error,
/// and SQLite has ended the transaction.
async fn refuse_commits(pool: &Pool<Sqlite>, refuse: bool) {
    let mut idle = Vec::new();
    while let Some(mut connection) = pool.try_acquire() {
        let mut handle = connection.lock_handle().await.unwrap();
        if refuse {
            handle.set_commit_hook(|| false);
        } else {
            handle.remove_commit_hook();
        }
        drop(handle);
        idle.push(connection);
    }
    drop(idle);
    settled(pool).await;
}

/// A write whose caller goes away before it is committed, on every connection.
async fn give_up_a_write(pool: &Pool<Sqlite>) {
    for _ in 0..pool.size() {
        if let Ok(mut tx) = pool.begin().await {
            let _ = can_write(&mut tx).await;
        }
        settled(pool).await;
    }
}

/// SQLite ends the whole transaction when the disk fills up. A second attempt at
/// the failed statement would then store that one row on its own, and a connection
/// sqlx still counts as inside that transaction would never really commit again.
#[tokio::test]
async fn a_transaction_ended_by_a_full_disk_leaves_no_rows_and_a_working_pool() {
    for nested in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("full.db");
        // Settled after every step, so that one connection does all the work.
        let pool = SessionStorage::create_pool(&path);
        sqlx::query("CREATE TABLE rows (payload BLOB NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        settled(&pool).await;
        let pages: i64 = sqlx::query_scalar("PRAGMA page_count")
            .fetch_one(&pool)
            .await
            .unwrap();
        settled(&pool).await;
        // Room for either row below, not for both.
        room(&pool, pages + 8).await;

        let insert = "INSERT INTO rows VALUES (zeroblob(20000))";
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(insert).execute(&mut *tx).await.unwrap();
        let error = if nested {
            let mut inner = tx.begin().await.unwrap();
            sqlx::query(insert).execute(&mut *inner).await
        } else {
            sqlx::query(insert).execute(&mut *tx).await
        };
        let error = error.expect_err("both rows fitted, so nothing was full");
        assert_code(&error.into(), FULL);
        drop(tx);
        settled(&pool).await;
        // Kept, because a disk that is still full may have no room to open another.
        // Nothing here nests transactions, so that one is only closed.
        assert_eq!(pool.size(), u32::from(!nested), "nested: {nested}");

        let mut other =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
                .await
                .unwrap();
        let count = "SELECT COUNT(*) FROM rows";
        let rows: i64 = sqlx::query_scalar(count)
            .fetch_one(&mut other)
            .await
            .unwrap();
        assert_eq!(rows, 0, "part of a failed transaction is in the store");

        // There is room again. A transaction that is given up, then one that is not.
        room(&pool, PLENTY).await;
        let mut given_up = pool.begin().await.unwrap();
        sqlx::query(insert).execute(&mut *given_up).await.unwrap();
        drop(given_up);
        settled(&pool).await;
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(insert).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        settled(&pool).await;
        assert_eq!(pool.size(), 1);

        let rows: i64 = sqlx::query_scalar(count)
            .fetch_one(&mut other)
            .await
            .unwrap();
        assert_eq!(rows, 1, "a committed row is not in the store");
        sqlx::query(insert)
            .execute(&mut other)
            .await
            .expect("the pool kept the write lock");
        pool.close().await;
    }
}

async fn say(sm: &SessionManager, id: &str, text: &str) -> Result<()> {
    let said = sm.add_message(id, &Message::user().with_text(text)).await;
    settled(&sm.storage().pool).await;
    said.map(|_| ())
}

/// What `sm` says it saved is in the store for everybody, and others can write.
async fn assert_saves_are_stored(sm: &SessionManager, id: &str, other: &mut SqliteConnection) {
    let (mut saved, mut refused) = (0, Vec::new());
    for n in 1..=6 {
        match say(sm, id, &format!("after-{n}")).await {
            Ok(()) => saved += 1,
            Err(error) => refused.push(format!("{error:#}")),
        }
    }
    let stored: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE content_json LIKE '%after-%'")
            .fetch_one(&mut *other)
            .await
            .unwrap();
    assert_eq!(
        stored, saved,
        "saved messages are missing; refused: {refused:?}"
    );
    assert_eq!(saved, 6, "refused with room on the disk: {refused:?}");
    can_write(other)
        .await
        .expect("the store kept its write lock");
}

#[tokio::test]
async fn messages_saved_after_a_full_disk_are_in_the_store() {
    let (dir, id) = seeded().await;
    let sm = manager(dir.path());
    sm.list_sessions().await.unwrap();
    settled(&sm.storage().pool).await;

    refuse_commits(&sm.storage().pool, true).await;
    for _ in 0..4 {
        say(&sm, &id, "too much for the disk")
            .await
            .expect_err("the commit went through");
    }
    refuse_commits(&sm.storage().pool, false).await;
    give_up_a_write(&sm.storage().pool).await;

    let mut other = another_process(dir.path()).await;
    assert_saves_are_stored(&sm, &id, &mut other).await;
    sm.close().await;
}

/// The same while the store is being opened, by a build with rows to bring up to
/// date.
#[tokio::test]
async fn an_open_that_met_a_full_disk_does_not_keep_the_write_lock() {
    let (dir, id) = seeded().await;
    let mut other = another_process(dir.path()).await;
    // Rows an earlier build wrote, each of which `reconcile_usage_schema` makes
    // longer, in a store with no page to spare.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO token_events (session_id, ts, total_tokens) SELECT ?, i, 1 FROM n",
    )
    .bind(&id)
    .execute(&mut other)
    .await
    .unwrap();
    sqlx::query("VACUUM").execute(&mut other).await.unwrap();

    let sm = manager(dir.path());
    room(&sm.storage().pool, 1).await;
    for _ in 0..4 {
        let error = sm
            .list_sessions()
            .await
            .expect_err("the store opened, so nothing was full");
        assert_code(&error, FULL);
        settled(&sm.storage().pool).await;
    }
    room(&sm.storage().pool, PLENTY).await;
    give_up_a_write(&sm.storage().pool).await;

    assert_saves_are_stored(&sm, &id, &mut other).await;
    sm.close().await;
}

/// Run `work` until it finishes, or drop it the moment it has waited `waits` times.
async fn dropped_after<T>(waits: usize, work: impl Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut waited = 0;
    std::future::poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(done) => Poll::Ready(Some(done)),
        Poll::Pending if waited == waits => Poll::Ready(None),
        Poll::Pending => {
            waited += 1;
            Poll::Pending
        }
    })
    .await
}

type Step = for<'a> fn(&'a Pool<Sqlite>) -> Pin<Box<dyn Future<Output = Result<()>> + 'a>>;

/// A request that is cancelled while it is the one opening the store drops these
/// steps wherever they happen to be.
#[tokio::test]
async fn an_open_dropped_part_way_does_not_keep_the_write_lock() {
    let (dir, _) = seeded().await;
    let pool = SessionStorage::create_pool(&db_path(dir.path()));
    let mut other = another_process(dir.path()).await;
    let steps: [(&str, Step); 3] = [
        ("reconcile_usage_schema", |pool| {
            Box::pin(SessionStorage::reconcile_usage_schema(pool))
        }),
        ("ensure_privacy_schema", |pool| {
            Box::pin(SessionStorage::ensure_privacy_schema(pool))
        }),
        ("retire_side_rows_of_deleted_chats", |pool| {
            Box::pin(SessionStorage::retire_side_rows_of_deleted_chats(pool))
        }),
    ];
    for (name, step) in steps {
        let (mut waits, mut drops) = (0, 0);
        // How often a step waits depends on how fast the store answers, so count
        // the drops themselves, and start over whenever the step got to its end.
        while drops < 60 {
            let finished = dropped_after(waits, step(&pool)).await;
            settled(&pool).await;
            if let Err(error) = can_write(&mut other).await {
                panic!("{name}, dropped after {waits} waits, kept the write lock: {error}");
            }
            if let Some(result) = finished {
                result.unwrap();
                waits = 0;
            } else {
                waits += 1;
                drops += 1;
            }
        }
    }
    pool.close().await;
}
