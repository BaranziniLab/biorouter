//! The record of every setting a chat changed (agent-settings design, "Undo and the journal").
//!
//! `<state>/settings/changes.jsonl`, one JSON object per line, mode 0600, the newest
//! [`KEEP`] kept. Each line is one change a chat made on request: its change id, when, which
//! chat, the setting and key, before and after, the tier it was decided at and how it was
//! approved. It holds no secret: the registry names none (census 7), and the values are
//! settings, not chat content. Changes the person makes by hand in Settings are theirs and are
//! not journaled.
//!
//! The journal serves three things: Undo (a change id the person or the chat that made it
//! reverts), `history` (the calling chat's own changes, never another chat's and never a chat
//! id), and the person's record. Undo never reads `tier` or `approved` to decide: the host
//! recomputes the tier from live values, so an edited journal cannot make a loosening reverse
//! look direct.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::registry::Tier;
use super::standing::Approved;

/// How many changes the journal keeps.
pub const KEEP: usize = 500;

/// One journaled change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub change_id: String,
    /// Milliseconds since the epoch.
    pub at_ms: u64,
    /// The chat the change was made from. Kept for Undo's binding only; never shown to a
    /// model.
    pub session_id: String,
    /// The registry id.
    pub setting: String,
    /// The key of a keyed family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The value before, as Settings shows it; `null` for unset.
    pub before: Value,
    /// The value after, as Settings shows it; `null` for unset.
    pub after: Value,
    pub tier: Tier,
    pub approved: Approved,
    /// The change this one reverted, for an Undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<String>,
}

impl JournalEntry {
    /// `id` or `id[key]`.
    pub fn address(&self) -> String {
        match &self.key {
            Some(key) => format!("{}[{key}]", self.setting),
            None => self.setting.clone(),
        }
    }
}

/// A fresh change id: short, unguessable, and safe in a URL path.
pub fn new_change_id() -> String {
    format!("c{}", uuid::Uuid::new_v4().simple())
}

/// Whether `text` has the shape [`new_change_id`] gives, so a route can refuse anything else
/// before it reads the journal.
pub fn is_change_id(text: &str) -> bool {
    text.len() == 33
        && text.strip_prefix('c').is_some_and(|hex| {
            hex.chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
        })
}

/// The journal file and the lock that serializes this process's writers.
pub struct Journal {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Journal {
    /// The journal under this installation's state folder.
    pub fn standard() -> Self {
        Self::at(crate::config::paths::Paths::in_state_dir("settings").join("changes.jsonl"))
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every entry, oldest first. A line that does not parse is skipped: a damaged line costs
    /// the change it described, never the others.
    pub fn entries(&self) -> Vec<JournalEntry> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.read_unlocked()
    }

    fn read_unlocked(&self) -> Vec<JournalEntry> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// Add `entries`, keeping the newest [`KEEP`]. The file is written whole to a sibling and
    /// renamed over, mode 0600, so a reader never sees half a line.
    pub fn append(&self, entries: &[JournalEntry]) -> std::io::Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut all = self.read_unlocked();
        all.extend(entries.iter().cloned());
        if all.len() > KEEP {
            all.drain(..all.len() - KEEP);
        }
        let dir = self
            .path
            .parent()
            .ok_or_else(|| std::io::Error::other("the journal has no folder"))?;
        std::fs::create_dir_all(dir)?;
        let mut staged = tempfile::NamedTempFile::new_in(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        for entry in &all {
            let line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
            staged.write_all(line.as_bytes())?;
            staged.write_all(b"\n")?;
        }
        staged.as_file().sync_all()?;
        staged.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    /// The entry with `change_id`.
    pub fn find(&self, change_id: &str) -> Option<JournalEntry> {
        self.entries()
            .into_iter()
            .find(|entry| entry.change_id == change_id)
    }

    /// The changes `session_id` made, newest first.
    pub fn made_by(&self, session_id: &str) -> Vec<JournalEntry> {
        let mut entries: Vec<JournalEntry> = self
            .entries()
            .into_iter()
            .filter(|entry| entry.session_id == session_id)
            .collect();
        entries.reverse();
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(session: &str, setting: &str, n: u64) -> JournalEntry {
        JournalEntry {
            change_id: new_change_id(),
            at_ms: n,
            session_id: session.into(),
            setting: setting.into(),
            key: None,
            before: json!(n),
            after: json!(n + 1),
            tier: Tier::Direct,
            approved: Approved::None,
            undoes: None,
        }
    }

    #[test]
    fn a_change_id_has_one_shape() {
        let id = new_change_id();
        assert!(is_change_id(&id), "{id}");
        assert!(!is_change_id("c../../etc"));
        assert!(!is_change_id(&id.to_uppercase()));
        assert!(!is_change_id(""));
    }

    /// Append, find and read back; the newest 500 are kept and the file is the person's only.
    #[test]
    fn the_journal_keeps_the_newest_and_finds_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::at(dir.path().join("settings/changes.jsonl"));
        assert!(journal.entries().is_empty());
        let first = entry("a", "approvals.max_turns", 0);
        journal.append(std::slice::from_ref(&first)).unwrap();
        assert_eq!(journal.find(&first.change_id), Some(first.clone()));

        let many: Vec<JournalEntry> = (1..=KEEP as u64 + 5)
            .map(|n| entry("b", "approvals.max_turns", n))
            .collect();
        journal.append(&many).unwrap();
        let kept = journal.entries();
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept.last().unwrap(), many.last().unwrap());
        assert!(
            journal.find(&first.change_id).is_none(),
            "the oldest rotated out"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(journal.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// A chat's history is its own, newest first; a damaged line costs only itself.
    #[test]
    fn a_chat_reads_only_its_own_changes() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::at(dir.path().join("changes.jsonl"));
        let mine = [entry("mine", "x.a", 1), entry("mine", "x.b", 2)];
        journal.append(&mine).unwrap();
        journal.append(&[entry("theirs", "x.c", 3)]).unwrap();
        let mut text = std::fs::read_to_string(journal.path()).unwrap();
        text.push_str("{not json\n");
        std::fs::write(journal.path(), text).unwrap();

        let history = journal.made_by("mine");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].setting, "x.b");
        assert!(journal.made_by("nobody").is_empty());
        assert_eq!(journal.entries().len(), 3);
    }
}
