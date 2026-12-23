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
//! [`Agent::reply`](crate::agents::Agent::reply) is the only user, so every surface is covered.
//! A file that cannot be opened, locked or written costs the note, never the turn. A note that
//! is due and cannot be stored costs the message: `Agent::reply` refuses it before it is
//! stored, and leaves the file as it is for the next one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// The words the file starts with. Of one length, so that changing one for the other rewrites
/// the file in place, which works on a full disk too.
const OPEN: &str = "open";
const TOLD: &str = "told";

/// What an earlier turn of the chat left: it did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unfinished {
    /// The id of the message that started it.
    pub prompt: String,
    /// The person knows why it ended: they were shown an error, or it was cancelled.
    pub person_knows: bool,
}

/// A chat's file, locked by the turn that runs in the chat. Dropping it lets go of the lock.
pub(crate) struct OpenTurn {
    file: File,
    left: Option<Unfinished>,
    /// The prompt of the turn that runs.
    running: Option<String>,
    cancel: Option<CancellationToken>,
    failed: Arc<AtomicBool>,
}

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
                file,
                left,
                running: None,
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
        let left = text
            .lines()
            .next()
            .and_then(|line| line.split_once(' '))
            .map(|(word, prompt)| Unfinished {
                prompt: prompt.to_string(),
                person_knows: word == TOLD,
            });
        Ok(Some((file, left)))
    }

    pub(crate) fn left(&self) -> Option<&Unfinished> {
        self.left.as_ref()
    }

    /// The turn of `prompt` runs from now on.
    pub(crate) fn start(&mut self, prompt: &str) {
        if self.running.as_deref() != Some(prompt) {
            self.write(&format!("{OPEN} {prompt}\n"));
            self.running = Some(prompt.to_string());
        }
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
        if let Some(prompt) = self.running.take() {
            self.write(&format!("{TOLD} {prompt}\n"));
        }
    }

    /// The turn ended. One that was cancelled counts as ended early.
    pub(crate) fn finish(mut self) {
        if !self.cancelled() && self.running.take().is_some() {
            self.write("");
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    }

    fn write(&mut self, text: &str) {
        let written = self
            .file
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.file.write_all(text.as_bytes()))
            .and_then(|()| self.file.set_len(text.len() as u64));
        if let Err(e) = written {
            warn!("cannot record whether the chat's turn finished: {e}");
        }
    }
}

impl Drop for OpenTurn {
    fn drop(&mut self) {
        if self.cancelled() {
            self.ended_early();
        }
        let _ = fs2::FileExt::unlock(&self.file);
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

    fn unfinished(prompt: &str, person_knows: bool) -> Option<Unfinished> {
        let prompt = prompt.to_string();
        Some(Unfinished {
            prompt,
            person_knows,
        })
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
        assert_eq!(left(folder.path()), unfinished("elsewhere", false));
    }
}
