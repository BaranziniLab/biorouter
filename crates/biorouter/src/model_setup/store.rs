//! Check results and changed-at markers on disk.
//!
//! - One result file per target under `<data>/models/checks/`, written to a
//!   temporary file and renamed into place, so a writer never rewrites another
//!   target's result and two targets written at once keep both.
//! - Changed-at markers beside them, under `changed/`: one per configuration
//!   key name the Config write observer reported, and one per target that
//!   [`super::changed`] named (a local download, delete, install or CLI
//!   update). A target's marker time is the newest of its own marker and the markers of every name
//!   it reads ([`super::KeyMap::reads`]).
//!
//! The observer writes markers by key name, not by target, because it runs
//!   inside the configuration write with its lock held: mapping a name to its
//!   targets needs the provider registry, which is read later, outside the lock,
//!   whenever a result is read or written.
//!
//! Nothing here holds a value. A result holds Biorouter's own sentences and an
//! error class; a marker holds a key's name and a time.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::checks::ModelCheck;
use crate::config::paths::Paths;

/// Where results and markers live.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

/// What [`Store::write_if_fresh`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    /// A marker the target reads is newer than the check's start: the
    /// settings changed while it ran, so its result was not kept.
    SettingsChanged,
}

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    name: String,
    changed_at: DateTime<Utc>,
}

impl Default for Store {
    fn default() -> Self {
        Self::at(Paths::in_data_dir("models/checks"))
    }
}

/// A file name for `text` that is safe on every platform and unique to it: its
/// plain characters, then a short digest of the whole.
fn file_stem(prefix: &str, text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let digest = Sha256::digest(text.as_bytes());
    let short: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}{plain}-{short}")
}

fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl Store {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn result_path(&self, target_id: &str) -> PathBuf {
        self.root.join(format!("{}.json", file_stem("", target_id)))
    }

    fn name_marker_path(&self, name: &str) -> PathBuf {
        self.root
            .join("changed")
            .join(format!("{}.json", file_stem("key-", name)))
    }

    fn target_marker_path(&self, target_id: &str) -> PathBuf {
        self.root
            .join("changed")
            .join(format!("{}.json", file_stem("target-", target_id)))
    }

    /// The last result kept for `target_id`, if any.
    pub fn read(&self, target_id: &str) -> Option<ModelCheck> {
        let bytes = std::fs::read(self.result_path(target_id)).ok()?;
        let check: ModelCheck = serde_json::from_slice(&bytes).ok()?;
        (check.target.id() == target_id).then_some(check)
    }

    fn write(&self, check: &ModelCheck) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(check).map_err(std::io::Error::other)?;
        write_atomically(&self.result_path(&check.target.id()), &bytes)
    }

    fn marker_time(path: &Path) -> Option<DateTime<Utc>> {
        let bytes = std::fs::read(path).ok()?;
        serde_json::from_slice::<Marker>(&bytes)
            .ok()
            .map(|marker| marker.changed_at)
    }

    fn mark(path: PathBuf, name: &str) {
        let marker = Marker {
            name: name.to_string(),
            changed_at: Utc::now(),
        };
        if let Ok(bytes) = serde_json::to_vec(&marker) {
            if let Err(error) = write_atomically(&path, &bytes) {
                tracing::warn!(%error, "could not record a model setup change");
            }
        }
    }

    /// Record that the configuration keys `names` changed now.
    pub fn mark_names(&self, names: &[String]) {
        for name in names {
            Self::mark(self.name_marker_path(name), name);
        }
    }

    /// Record that `target_id` changed now, for a change that is not a
    /// configuration write.
    pub fn mark_target(&self, target_id: &str) {
        Self::mark(self.target_marker_path(target_id), target_id);
    }

    /// The newest change that touches `target_id`: its own marker, and the
    /// marker of every configuration name `reads` says it reads.
    pub fn newest_change(
        &self,
        target_id: &str,
        reads: &dyn Fn(&str) -> bool,
    ) -> Option<DateTime<Utc>> {
        let names = std::fs::read_dir(self.root.join("changed"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("key-"))
            .filter_map(|entry| std::fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<Marker>(&bytes).ok())
            .filter(|marker| reads(&marker.name))
            .map(|marker| marker.changed_at);
        names
            .chain(Self::marker_time(&self.target_marker_path(target_id)))
            .max()
    }

    /// Keep `check` unless a change it reads is newer than its start. No lock is
    /// needed: markers and results are separate files, and a rename is atomic.
    pub fn write_if_fresh(&self, check: &ModelCheck, reads: &dyn Fn(&str) -> bool) -> WriteOutcome {
        let target_id = check.target.id();
        if self
            .newest_change(&target_id, reads)
            .is_some_and(|changed| changed >= check.started_at)
        {
            return WriteOutcome::SettingsChanged;
        }
        if let Err(error) = self.write(check) {
            tracing::warn!(%error, target = %target_id, "could not keep a model check result");
        }
        WriteOutcome::Written
    }

    /// The last result for `target_id`, unless a change it reads came after
    /// that check started: then the result no longer says anything about the
    /// settings, and the row reads Not checked.
    pub fn current(&self, target_id: &str, reads: &dyn Fn(&str) -> bool) -> Option<ModelCheck> {
        let check = self.read(target_id)?;
        match self.newest_change(target_id, reads) {
            Some(changed) if changed >= check.started_at => None,
            _ => Some(check),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_setup::checks::{Outcome, StepResult};
    use crate::model_setup::CheckTarget;

    fn result(target: CheckTarget, started_at: DateTime<Utc>) -> ModelCheck {
        ModelCheck {
            target,
            model: Some("m".into()),
            outcome: Outcome::Passed,
            steps: vec![StepResult::new("Reply", Outcome::Passed, "It answered.", 3)],
            fix: None,
            started_at,
            checked_at: started_at,
        }
    }

    #[test]
    fn a_check_that_started_before_a_change_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let target = CheckTarget::chat("openai", None);
        let started = Utc::now() - chrono::Duration::seconds(5);
        store.mark_names(&["OPENAI_API_KEY".to_string()]);
        let names = |name: &str| matches!(name, "OPENAI_API_KEY" | "OPENAI_HOST");
        assert_eq!(
            store.write_if_fresh(&result(target.clone(), started), &names),
            WriteOutcome::SettingsChanged
        );
        assert!(store.read(&target.id()).is_none(), "nothing was kept");

        // A check that started after the change is kept.
        let later = Utc::now() + chrono::Duration::milliseconds(5);
        assert_eq!(
            store.write_if_fresh(&result(target.clone(), later), &names),
            WriteOutcome::Written
        );
        assert!(store.current(&target.id(), &names).is_some());
    }

    #[test]
    fn two_targets_written_at_once_keep_both_results() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let now = Utc::now();
        let targets: Vec<CheckTarget> = (0..8)
            .map(|i| CheckTarget::chat(&format!("provider_{i}"), None))
            .collect();
        std::thread::scope(|scope| {
            for target in &targets {
                let store = store.clone();
                let check = result(target.clone(), now);
                scope.spawn(move || store.write_if_fresh(&check, &|_| false));
            }
        });
        for target in &targets {
            assert_eq!(
                store.read(&target.id()).map(|check| check.target),
                Some(target.clone())
            );
        }
    }

    #[test]
    fn an_outside_edit_keeps_the_last_result_and_its_age() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let target = CheckTarget::chat("anthropic", None);
        let started = Utc::now() - chrono::Duration::days(3);
        let reads = |name: &str| name == "ANTHROPIC_API_KEY";
        assert_eq!(
            store.write_if_fresh(&result(target.clone(), started), &reads),
            WriteOutcome::Written
        );
        // A hand edit of config.yaml reaches no observer, so no marker moves:
        // the result stays, with its age.
        let kept = store.current(&target.id(), &reads).expect("kept");
        assert_eq!(kept.checked_at, started);

        // A change to a key the target does not read leaves it alone.
        store.mark_names(&["OPENAI_HOST".to_string()]);
        assert!(store.current(&target.id(), &reads).is_some());

        // A write Biorouter makes to a key it reads drops it.
        store.mark_names(&["ANTHROPIC_API_KEY".to_string()]);
        assert!(store.current(&target.id(), &reads).is_none());

        // So does an explicit change to the target itself.
        let other = CheckTarget::speech("base.en");
        store.write_if_fresh(&result(other.clone(), started), &|_| false);
        assert!(store.current(&other.id(), &|_| false).is_some());
        store.mark_target(&other.id());
        assert!(store.current(&other.id(), &|_| false).is_none());
    }

    #[test]
    fn file_names_are_plain_and_distinct() {
        let a = file_stem("", "chat/ollama/qwen3.8:27b");
        let b = file_stem("", "chat/ollama/qwen3.8_27b");
        assert_ne!(a, b);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
