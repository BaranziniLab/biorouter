//! Which chats have a turn that started and did not finish.
//!
//! A turn stores its rows only as its steps end, so a process that is killed leaves a chat
//! that ends on the person's message, or on a tool's result. The next message is then joined
//! with that one (`fix_conversation`), and the model runs the old request again. The rows
//! alone cannot say that this happened: a compacted chat, a fork and a turn that runs in
//! another process look the same. So each chat has one small file beside the store, which a
//! running turn holds locked and which names the prompt of the last turn that did not finish.
//! The system lets go of the lock when a process ends, however it ends.
//!
//! A call's row is stored with its result, once its step ends, so the calls that were running
//! are not in the chat either. The file names their tools, and nothing else about them, so that
//! the note for the model can say exactly what is missing ([`CallRecord`]).
//!
//! ```text
//! open msg_1f0c...        the prompt, and whether the person knows (`told`)
//! ["developer__shell"]    the calls that started and are not stored, `?` when nobody can tell
//! ```
//!
//! [`Agent::reply`](crate::agents::Agent::reply) is the only user, so every surface is covered.
//! A file that cannot be opened, locked or written costs the note, never the turn. A note that
//! is due and cannot be stored costs the message: `Agent::reply` refuses it before it is
//! stored, and leaves the file as it is for the next one.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::conversation::message::{Message, MessageContent};
use crate::session::session_manager::deferred_writes::is_pending;

/// The words the file starts with. Of one length, so that changing one for the other rewrites
/// the file in place, which works on a full disk too.
const OPEN: &str = "open";
const TOLD: &str = "told";

/// In place of the calls, when calls may have run that this process did not start itself.
const NOT_KNOWN: &str = "?";

/// What an earlier turn of the chat left: it did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unfinished {
    /// The id of the message that started it.
    pub prompt: String,
    /// The person knows why it ended: they were shown an error, or it was cancelled.
    pub person_knows: bool,
    /// The tool of each call that had started and is not in the chat. `None` when that is not
    /// known, as with a file from before this was written down.
    pub calls: Option<Vec<String>>,
}

/// A chat's file, locked by the turn that runs in the chat. Dropping it lets go of the lock.
pub(crate) struct OpenTurn {
    mark: Arc<Mutex<Mark>>,
    left: Option<Unfinished>,
    cancel: Option<CancellationToken>,
    failed: Arc<AtomicBool>,
}

/// What the file of a running turn says.
struct Mark {
    file: File,
    /// The prompt of the turn that runs.
    prompt: Option<String>,
    told: bool,
    /// The calls that started and are not stored: the id of the call and its tool.
    calls: Vec<(String, String)>,
    /// Whether `calls` holds every one of them.
    all_known: bool,
}

/// The marks of the turns that an agent runs, by chat.
#[derive(Default)]
pub(crate) struct OpenTurns(Mutex<HashMap<String, CallRecord>>);

/// Where a turn's tool calls are written down. Without a mark, or after its turn, nothing is.
#[derive(Clone, Default)]
pub(crate) struct CallRecord(Weak<Mutex<Mark>>);

fn folder(sessions: &Path) -> PathBuf {
    sessions.join("open-turns")
}

fn path(sessions: &Path, session_id: &str) -> PathBuf {
    folder(sessions).join(format!("{:x}", Sha256::digest(session_id.as_bytes())))
}

/// Forget a deleted chat.
pub(crate) fn forget(sessions: &Path, session_id: &str) {
    let _ = std::fs::remove_file(path(sessions, session_id));
}

/// Forget every chat, once all of them are deleted.
pub(crate) fn forget_all(sessions: &Path) {
    let _ = std::fs::remove_dir_all(folder(sessions));
}

impl OpenTurn {
    /// Take the chat for a turn. `None` while another turn holds it, in this process or in
    /// another one. `cancel` is the token that stops the turn.
    pub(crate) fn take(
        sessions: &Path,
        session_id: &str,
        cancel: Option<CancellationToken>,
    ) -> Option<Self> {
        match Self::open(&path(sessions, session_id)) {
            Ok(Some((file, left))) => Some(Self {
                mark: Arc::new(Mutex::new(Mark {
                    file,
                    prompt: None,
                    told: false,
                    calls: Vec::new(),
                    all_known: true,
                })),
                left,
                cancel,
                failed: Arc::default(),
            }),
            Ok(None) => None,
            Err(e) => {
                warn!("cannot tell whether the chat's last turn finished: {e}");
                None
            }
        }
    }

    fn open(path: &Path) -> std::io::Result<Option<(File, Option<Unfinished>)>> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                return Ok(None)
            }
            Err(e) => return Err(e),
        }
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        // A process killed in the middle of a write can leave the end of an older text behind
        // these two lines.
        let mut lines = text.lines();
        let left = lines
            .next()
            .and_then(|line| line.split_once(' '))
            .map(|(word, prompt)| Unfinished {
                prompt: prompt.to_string(),
                person_knows: word == TOLD,
                calls: lines
                    .next()
                    .and_then(|calls| serde_json::from_str(calls).ok()),
            });
        Ok(Some((file, left)))
    }

    pub(crate) fn left(&self) -> Option<&Unfinished> {
        self.left.as_ref()
    }

    /// The turn of `prompt` runs from now on.
    pub(crate) fn start(&mut self, prompt: &str) {
        let mut mark = lock(&self.mark);
        if mark.prompt.as_deref() == Some(prompt) {
            return;
        }
        // The same message again goes on with its turn, and what ran before is still missing.
        if let Some(left) = self.left.as_ref().filter(|left| left.prompt == prompt) {
            let calls = left.calls.iter().flatten();
            mark.calls = calls.map(|tool| (String::new(), tool.clone())).collect();
            mark.all_known = left.calls.is_some();
        }
        mark.prompt = Some(prompt.to_string());
        mark.write();
    }

    /// Set by a turn just before it ends on an error that it can only say in an ordinary
    /// message. Nothing else tells that message from an answer.
    pub(crate) fn failure(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.failed)
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// The turn ended early, and the person knows. They do not know of a turn that the end of
    /// this process stopped, and the note that says so may not be stored in time, so its mark
    /// stays open for the next message.
    pub(crate) fn ended_early(&mut self) {
        if self.cancelled() && super::stopped_turn::process_is_ending() {
            return;
        }
        let mut mark = lock(&self.mark);
        if mark.prompt.is_some() && !mark.told {
            mark.told = true;
            mark.write();
        }
    }

    /// The turn ended. One that was cancelled counts as ended early.
    pub(crate) fn finish(self) {
        if self.cancelled() {
            return;
        }
        let mut mark = lock(&self.mark);
        if !mark.told && mark.prompt.take().is_some() {
            mark.write();
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    }
}

impl Drop for OpenTurn {
    fn drop(&mut self) {
        if self.cancelled() {
            self.ended_early();
        }
        let _ = fs2::FileExt::unlock(&lock(&self.mark).file);
    }
}

impl Mark {
    /// Write the file anew: its prompt and its calls, or nothing once the turn has finished.
    fn write(&mut self) {
        let word = if self.told { TOLD } else { OPEN };
        let (turn, calls) = match &self.prompt {
            Some(prompt) => {
                let calls = match self.running() {
                    Some(tools) => serde_json::json!(tools).to_string(),
                    None => NOT_KNOWN.to_string(),
                };
                (format!("{word} {prompt}\n"), format!("{calls}\n"))
            }
            None => Default::default(),
        };
        let text = format!("{turn}{calls}");
        let written = self
            .file
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.file.write_all(text.as_bytes()))
            .and_then(|()| self.file.set_len(text.len() as u64));
        if let Err(e) = written {
            warn!("cannot record whether the chat's turn finished: {e}");
            // What it said about the calls is no longer so. A full disk still takes this.
            let _ = self.file.set_len(turn.len() as u64);
        }
    }

    /// The tools of the calls that started and are not stored ([`Unfinished::calls`]).
    fn running(&self) -> Option<Vec<String>> {
        let known = self.all_known || !self.calls.is_empty();
        known.then(|| self.calls.iter().map(|(_, tool)| tool.clone()).collect())
    }
}

fn lock(mark: &Mutex<Mark>) -> MutexGuard<'_, Mark> {
    mark.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OpenTurns {
    /// `turn` runs in this chat.
    pub(crate) fn add(&self, session_id: &str, turn: &OpenTurn) {
        let mut turns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        turns.retain(|_, record| record.0.strong_count() > 0);
        turns.insert(
            session_id.to_string(),
            CallRecord(Arc::downgrade(&turn.mark)),
        );
    }

    /// Where the calls of the turn that runs in this chat are written down.
    pub(crate) fn calls_of(&self, session_id: &str) -> CallRecord {
        let turns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        turns.get(session_id).cloned().unwrap_or_default()
    }

    /// What the chat's last turn left, when it did not finish, and the chat itself, so that no
    /// other process closes the turn as well. A terminal still holds the turn when it asks.
    pub(crate) fn left_in(
        &self,
        sessions: &Path,
        session_id: &str,
    ) -> (Option<Unfinished>, Option<OpenTurn>) {
        if let Some(running) = self.calls_of(session_id).0.upgrade() {
            let mark = lock(&running);
            let left = mark.prompt.clone().map(|prompt| Unfinished {
                prompt,
                person_knows: mark.told,
                calls: mark.running(),
            });
            return (left, None);
        }
        let mut chat = OpenTurn::take(sessions, session_id, None);
        (chat.as_mut().and_then(|chat| chat.left.take()), chat)
    }
}

impl CallRecord {
    /// This call runs now: it was allowed, and nothing is left to wait for.
    pub(crate) fn started(&self, call: &str, tool: &str) {
        self.change(|mark| {
            mark.calls.push((call.to_string(), tool.to_string()));
            true
        });
    }

    /// The chat holds these rows now. A row that a full disk keeps out of the store does not
    /// count ([`is_pending`]).
    pub(crate) fn stored(&self, rows: &[Message]) {
        self.change(|mark| {
            let before = mark.calls.len();
            for row in rows.iter().filter(|row| !is_pending(row)) {
                for part in &row.content {
                    if let MessageContent::ToolResponse(response) = part {
                        mark.calls.retain(|(call, _)| *call != response.id);
                    }
                }
            }
            mark.calls.len() != before
        });
    }

    /// From here on a program of the provider's runs calls of its own, which nobody writes down.
    pub(crate) fn not_all_known(&self) {
        self.change(|mark| std::mem::take(&mut mark.all_known));
    }

    fn change(&self, change: impl FnOnce(&mut Mark) -> bool) {
        if let Some(mark) = self.0.upgrade() {
            let mut mark = lock(&mark);
            if mark.prompt.is_some() && change(&mut mark) {
                mark.write();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "20260101_1";

    fn left(sessions: &Path) -> Option<Unfinished> {
        OpenTurn::take(sessions, CHAT, None)
            .expect("nobody holds the chat")
            .left()
            .cloned()
    }

    /// With no call of its own that was running.
    fn unfinished(prompt: &str, person_knows: bool) -> Option<Unfinished> {
        Some(Unfinished {
            prompt: prompt.to_string(),
            person_knows,
            calls: Some(Vec::new()),
        })
    }

    fn mark(sessions: &Path) -> PathBuf {
        path(sessions, CHAT)
    }

    /// The calls that a turn which is dropped now leaves.
    fn left_by(sessions: &Path, turn: OpenTurn) -> Option<Vec<String>> {
        drop(turn);
        left(sessions).expect("it did not finish").calls
    }

    fn ran(tools: &[&str]) -> Option<Vec<String>> {
        Some(tools.iter().map(ToString::to_string).collect())
    }

    /// A turn of `prompt`, and where its calls are written down.
    fn turn(sessions: &Path, prompt: &str) -> (OpenTurn, CallRecord) {
        let mut turn = OpenTurn::take(sessions, CHAT, None).unwrap();
        turn.start(prompt);
        let turns = OpenTurns::default();
        turns.add(CHAT, &turn);
        let calls = turns.calls_of(CHAT);
        (turn, calls)
    }

    fn result(call: &str) -> Message {
        Message::user().with_tool_response(
            call,
            Ok(rmcp::model::CallToolResult::success(vec![
                rmcp::model::Content::text("four"),
            ])),
        )
    }

    /// The names say what is missing from the chat, and nothing else about the calls is
    /// written.
    #[test]
    fn a_turn_leaves_the_calls_that_are_not_stored() {
        let start = |folder: &Path| {
            let (turn, calls) = turn(folder, "first");
            calls.started("1", "shell");
            calls.started("2", "read");
            calls.started("3", "shell");
            (turn, calls)
        };
        let folder = tempfile::tempdir().unwrap();
        // Windows lets nobody else read the file while the turn holds it.
        drop(start(folder.path()));
        assert_eq!(
            std::fs::read_to_string(mark(folder.path())).unwrap(),
            "open first\n[\"shell\",\"read\",\"shell\"]\n"
        );

        let folder = tempfile::tempdir().unwrap();
        let (turn, calls) = start(folder.path());
        calls.stored(&[Message::assistant().with_text("Counting."), result("1")]);
        assert_eq!(left_by(folder.path(), turn), ran(&["read", "shell"]));
    }

    #[test]
    fn a_turn_whose_calls_are_all_stored_leaves_none() {
        let folder = tempfile::tempdir().unwrap();
        let (turn, calls) = turn(folder.path(), "first");
        calls.started("1", "shell");
        let refused = rmcp::model::ErrorData::internal_error("it failed", None);
        calls.stored(&[Message::user().with_tool_response("1", Err(refused))]);
        assert_eq!(left_by(folder.path(), turn), ran(&[]));
    }

    /// The rows of the last step are stored after the turn has said why it ends.
    #[test]
    fn a_turn_that_ended_early_keeps_its_calls_until_they_are_stored() {
        let folder = tempfile::tempdir().unwrap();
        let (mut turn, calls) = turn(folder.path(), "failed");
        calls.started("1", "shell");
        calls.started("2", "read");
        turn.ended_early();
        calls.stored(&[result("2")]);
        turn.finish();
        assert_eq!(
            left(folder.path()),
            Some(Unfinished {
                calls: ran(&["shell"]),
                ..unfinished("failed", true).unwrap()
            })
        );
    }

    /// No call can then be ruled out, but one that this process started is still named.
    #[test]
    fn a_turn_whose_calls_are_not_all_known_does_not_say_that_none_ran() {
        let folder = tempfile::tempdir().unwrap();
        let (first, calls) = turn(folder.path(), "first");
        calls.not_all_known();
        assert_eq!(left_by(folder.path(), first), None);

        let (second, calls) = turn(folder.path(), "second");
        calls.not_all_known();
        calls.started("1", "shell");
        assert_eq!(left_by(folder.path(), second), ran(&["shell"]));
    }

    /// An earlier version wrote one line. A file that a killed process was in the middle of
    /// writing has no second line that can be read either.
    #[test]
    fn a_mark_without_its_calls_does_not_say_that_none_ran() {
        let folder = tempfile::tempdir().unwrap();
        drop(turn(folder.path(), "first"));
        for (text, person_knows) in [
            ("open first\n", false),
            ("told first\n", true),
            ("open first\n[\"she", false),
            ("open first\n[\"shell\"]read\"]\n", false),
            ("open first\n?\n\"]\n", false),
        ] {
            std::fs::write(mark(folder.path()), text).unwrap();
            assert_eq!(
                left(folder.path()),
                Some(Unfinished {
                    calls: None,
                    ..unfinished("first", person_knows).unwrap()
                }),
                "{text:?}"
            );
        }
    }

    /// The same message again goes on with its turn. What its first try ran is still missing
    /// from the chat, and the second try can call the same tool.
    #[test]
    fn a_retry_keeps_the_calls_of_the_try_before() {
        let folder = tempfile::tempdir().unwrap();
        let (first, calls) = turn(folder.path(), "sent twice");
        calls.started("1", "shell");
        drop(first);
        let (again, calls) = turn(folder.path(), "sent twice");
        calls.started("1", "read");
        calls.stored(&[result("1")]);
        assert_eq!(left_by(folder.path(), again), ran(&["shell"]));

        let (next, _) = turn(folder.path(), "another");
        assert_eq!(left_by(folder.path(), next), ran(&[]));

        // As an earlier version left it.
        std::fs::write(mark(folder.path()), "open old\n").unwrap();
        let (again, _) = turn(folder.path(), "old");
        assert_eq!(left_by(folder.path(), again), None);
    }

    #[test]
    fn a_call_without_a_turn_is_written_nowhere() {
        let folder = tempfile::tempdir().unwrap();
        let turns = OpenTurns::default();
        turns.calls_of(CHAT).started("1", "shell");

        let first = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turns.add(CHAT, &first);
        turns.calls_of(CHAT).started("1", "shell");
        drop(first);
        assert_eq!(left(folder.path()), None, "its prompt was not stored");

        let (first, calls) = turn(folder.path(), "first");
        first.finish();
        calls.started("1", "shell");
        assert_eq!(left(folder.path()), None, "it has finished");
    }

    #[test]
    fn a_turn_that_is_dropped_stays_open_and_one_that_ends_does_not() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(left(folder.path()), None);

        let mut turn = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turn.start("a-long-first-prompt");
        drop(turn);
        assert_eq!(
            left(folder.path()),
            unfinished("a-long-first-prompt", false)
        );

        let mut turn = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turn.start("second");
        drop(turn);
        assert_eq!(left(folder.path()), unfinished("second", false));

        // A turn that never started changes nothing.
        OpenTurn::take(folder.path(), CHAT, None).unwrap().finish();
        assert_eq!(left(folder.path()), unfinished("second", false));

        let mut turn = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turn.start("third");
        turn.finish();
        assert_eq!(left(folder.path()), None);
    }

    #[test]
    fn a_turn_the_person_knows_about_says_so_even_when_its_stream_runs_out() {
        let folder = tempfile::tempdir().unwrap();
        let mut turn = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turn.start("failed");
        turn.ended_early();
        turn.finish();
        assert_eq!(left(folder.path()), unfinished("failed", true));

        for finish in [true, false] {
            let cancel = CancellationToken::new();
            let mut turn = OpenTurn::take(folder.path(), CHAT, Some(cancel.clone())).unwrap();
            turn.start("cancelled");
            cancel.cancel();
            if finish {
                turn.finish();
            } else {
                drop(turn);
            }
            assert_eq!(left(folder.path()), unfinished("cancelled", true));
        }
    }

    /// A terminal asks while it still holds the turn, every other surface after it let go.
    #[test]
    fn what_a_turn_left_is_read_with_or_without_the_turn() {
        let folder = tempfile::tempdir().unwrap();
        let turns = OpenTurns::default();
        let read = || turns.left_in(folder.path(), CHAT);
        assert_eq!(read().0, None, "no turn");

        let cancel = CancellationToken::new();
        let mut turn = OpenTurn::take(folder.path(), CHAT, Some(cancel.clone())).unwrap();
        turns.add(CHAT, &turn);
        assert_eq!(read().0, None, "it has not started");
        turn.start("canceled");
        turns.calls_of(CHAT).started("1", "shell");
        cancel.cancel();
        assert_eq!(read().0.expect("held").calls, ran(&["shell"]));
        drop(turn);
        let (left, chat) = read();
        assert_eq!(left.expect("let go").calls, ran(&["shell"]));
        assert!(OpenTurn::take(folder.path(), CHAT, None).is_none());
        drop(chat);
        assert_eq!(
            read().0.expect("reading changes nothing").prompt,
            "canceled"
        );
    }

    #[test]
    fn a_chat_has_one_holder_and_a_deleted_one_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let mut turn = OpenTurn::take(folder.path(), CHAT, None).unwrap();
        turn.start("first");
        assert!(OpenTurn::take(folder.path(), CHAT, None).is_none());
        assert!(OpenTurn::take(folder.path(), "another", None).is_some());
        drop(turn);
        forget(folder.path(), CHAT);
        assert_eq!(left(folder.path()), None);
    }

    /// Run by the test below in a process of its own, which is then killed.
    #[test]
    fn hold_the_chat_until_killed() {
        let Some(folder) = std::env::var_os("OPEN_TURN_TEST_HOLDS") else {
            return;
        };
        let folder = PathBuf::from(folder);
        let mut turn = OpenTurn::take(&folder, CHAT, None).unwrap();
        turn.start("elsewhere");
        let turns = OpenTurns::default();
        turns.add(CHAT, &turn);
        turns.calls_of(CHAT).started("1", "shell");
        std::fs::write(folder.join("held"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(120));
    }

    #[test]
    fn a_turn_in_another_process_holds_the_chat_until_that_process_ends() {
        let folder = tempfile::tempdir().unwrap();
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agents::open_turn::tests::hold_the_chat_until_killed",
            ])
            .env("OPEN_TURN_TEST_HOLDS", folder.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let waiting = std::time::Instant::now();
        while !folder.path().join("held").exists() {
            assert!(waiting.elapsed().as_secs() < 60, "the other process holds");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let held = OpenTurn::take(folder.path(), CHAT, None).is_none();
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(held, "a turn runs elsewhere");
        let left = left(folder.path()).unwrap();
        assert_eq!(
            (left.prompt.as_str(), left.person_knows),
            ("elsewhere", false)
        );
        assert_eq!(left.calls, ran(&["shell"]));
    }
}
