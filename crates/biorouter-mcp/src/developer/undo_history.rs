//! Persisted, per-path undo history for the developer extension (BR-44).
//!
//! Historically the `text_editor` undo stack was an in-process
//! `Arc<Mutex<HashMap<PathBuf, Vec<String>>>>` created fresh in
//! `DeveloperServer::new()`: it died with the developer-server process, was
//! never persisted, and only covered files touched via `text_editor`
//! (`shell` redirects and plain `write`s were invisible to it).
//!
//! `FileHistory` keeps the same in-memory LIFO-of-whole-file-snapshots
//! semantics but adds two things the review asked for:
//!   1. When a session working directory is known, it mirrors the stack to a
//!      JSON file under the config dir so `undo_edit` survives a restart.
//!   2. It is also fed by `shell` redirect targets and the `write` command, so
//!      `undo_edit` covers `>`/`>>` writes and whole-file overwrites, not just
//!      `str_replace`/`insert`/diff edits.
//!
//! This is the incremental, `text_editor`-native counterpart to the richer
//! shadow-git checkpointing in BR-43.

use biorouter_sandbox::bounded_fs::{AccessMode, BoundedFs, BoundedPath};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

use serde::{Deserialize, Serialize};

/// Cap on retained snapshots per file. Bounds RAM and the persisted JSON so a
/// hot-edited file cannot grow the history without bound; when exceeded the
/// oldest snapshot is dropped.
const MAX_SNAPSHOTS_PER_FILE: usize = 50;

/// On-disk shape of the history. Keyed by the path's lossy string form, which
/// round-trips for UTF-8 paths (every practical case).
#[derive(Default, Serialize, Deserialize)]
struct PersistedHistory {
    files: HashMap<String, Vec<Snapshot>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Snapshot {
    Legacy(String),
    Bound {
        content: String,
        #[serde(default)]
        legacy: bool,
    },
}
impl Snapshot {
    fn content(&self) -> &str {
        match self {
            Self::Legacy(content) | Self::Bound { content, .. } => content,
        }
    }
    fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy(_) | Self::Bound { legacy: true, .. })
    }
}

/// Per-path LIFO of whole-file snapshots backing `undo_edit`.
#[derive(Default)]
pub struct FileHistory {
    inner: Mutex<HashMap<PathBuf, Vec<Snapshot>>>,
    /// When set, every mutation is mirrored to this JSON file (best-effort).
    persist_path: Option<BoundedPath>,
    persistence_notice: Option<String>,
    notice_sent: AtomicBool,
}

impl FileHistory {
    /// In-memory only — the pre-BR-44 behavior. Used when no session working
    /// directory is known (e.g. the bare `biorouter mcp developer` transport).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Persist history to `<config>/developer_undo/<hash>.json`, keyed by the
    /// session working directory, loading any prior history for that directory.
    /// Falls back to in-memory when persistence is disabled or no config
    /// directory can be resolved.
    pub fn persistent(working_dir: &Path) -> Self {
        let Some(path) = persist_path_for(working_dir) else {
            return Self::in_memory();
        };
        match private_history_path(&path) {
            Ok(path) => {
                let inner = load(&path).unwrap_or_default();
                Self { inner: Mutex::new(inner), persist_path: Some(path), persistence_notice: None, notice_sent: AtomicBool::new(false) }
            },
            Err(error) => Self {
                persistence_notice: Some(format!("Undo remains available for this session. Persistent undo is disabled because its storage could not be made private: {error}. Use a user-owned local configuration folder with private access controls to retain undo across restarts.")),
                ..Self::in_memory()
            },
        }
    }

    pub(crate) fn take_persistence_notice(&self) -> Option<String> {
        self.persistence_notice
            .as_ref()
            .filter(|_| !self.notice_sent.swap(true, Ordering::AcqRel))
            .cloned()
    }

    /// Snapshot the current on-disk content of `path` (empty string if it does
    /// not yet exist) onto its undo stack.
    #[cfg(test)]
    pub fn snapshot(&self, path: &Path) -> std::io::Result<()> {
        let content = if path.exists() {
            std::fs::read_to_string(path)?
        } else {
            String::new()
        };
        self.record(path, content);
        Ok(())
    }

    pub(crate) fn record(&self, path: &Path, content: String) {
        let mut guard = self.inner.lock().unwrap();
        let stack = guard.entry(path.to_path_buf()).or_default();
        stack.push(Snapshot::Bound {
            content,
            legacy: false,
        });
        let overflow = stack.len().saturating_sub(MAX_SNAPSHOTS_PER_FILE);
        if overflow > 0 {
            stack.drain(0..overflow);
        }
        self.persist(&guard);
    }

    /// Pop the most recent snapshot for `path`, if any.
    #[cfg(test)]
    pub fn pop(&self, path: &Path) -> Option<String> {
        let mut guard = self.inner.lock().unwrap();
        let popped = guard.get_mut(path).and_then(Vec::pop);
        if popped.is_some() {
            self.persist(&guard);
        }
        popped.map(|snapshot| snapshot.content().to_owned())
    }

    pub(crate) fn snapshot_bounded(
        &self,
        path: &biorouter_sandbox::bounded_fs::BoundedPath,
    ) -> std::io::Result<()> {
        let content = match path.read_to_string() {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        self.record(&path.try_history_key()?, content);
        Ok(())
    }

    pub(crate) fn restore_with(
        &self,
        path: &Path,
        read_current: impl FnOnce() -> std::io::Result<String>,
        restore: impl FnOnce(&str) -> std::io::Result<()>,
    ) -> std::io::Result<bool> {
        let mut guard = self.inner.lock().unwrap();
        let Some(snapshot) = guard.get(path).and_then(|stack| stack.last()).cloned() else {
            return Ok(false);
        };
        let content = snapshot.content();
        let legacy = snapshot.is_legacy();
        // Persist the recovery copy before enrolling a legacy restore. Earlier
        // versions recorded only path names, so original object identity cannot
        // be recovered from that data.
        if legacy {
            let current = read_current()?;
            guard.get_mut(path).unwrap().push(Snapshot::Bound {
                content: current,
                legacy: false,
            });
            if let Err(error) = self.persist_result(&guard) {
                guard.get_mut(path).unwrap().pop();
                return Err(error);
            }
        }
        if let Err(error) = restore(content) {
            if legacy {
                guard.get_mut(path).unwrap().pop();
            }
            self.persist(&guard);
            return Err(error);
        }
        let stack = guard.get_mut(path).unwrap();
        if legacy {
            stack.remove(stack.len() - 2);
        } else {
            stack.pop();
        }
        self.persist(&guard);
        Ok(true)
    }

    pub(crate) fn persistent_for_filesystem(working_dir: &Path, filesystem: &BoundedFs) -> Self {
        let mut history = Self::persistent(working_dir);
        let mut enrolled = 0;
        let mut retained = 0;
        {
            let mut guard = history.inner.lock().unwrap();
            let names: Vec<_> = guard
                .keys()
                .filter(|path| path.is_absolute())
                .cloned()
                .collect();
            for name in names {
                let key = filesystem.bind(&name, AccessMode::Read).and_then(|bound| {
                    if !bound.is_file()? {
                        return Err(std::io::Error::other(
                            "Legacy undo target is not an existing regular file",
                        ));
                    }
                    let policy = crate::secret_guard::SecretGuard::for_bounded_path(&bound)?;
                    if policy.is_denied(&name) || policy.is_denied(&bound.absolute_path()) {
                        return Err(std::io::Error::other(
                            "Legacy undo target is restricted by file policy",
                        ));
                    }
                    bound.try_history_key()
                });
                let Ok(key) = key else {
                    retained += 1;
                    continue;
                };
                let snapshots = guard.remove(&name).unwrap_or_default();
                let mut legacy: Vec<_> = snapshots
                    .into_iter()
                    .map(|snapshot| Snapshot::Bound {
                        content: snapshot.content().to_owned(),
                        legacy: true,
                    })
                    .collect();
                if let Some(current) = guard.remove(&key) {
                    legacy.extend(current);
                }
                guard.insert(key, legacy);
                enrolled += 1;
            }
            if enrolled > 0 {
                history.persist(&guard);
            }
        }
        if enrolled > 0 || retained > 0 {
            history.persistence_notice = Some(format!("Legacy undo history used path names without object identities. {enrolled} existing workspace file(s) were enrolled to this selected folder; their current contents will be preserved before any legacy restore. {retained} outside, restricted, or unresolved entry/entries remain private and were not enrolled. To recover them, explicitly authorize their actual folder and preview the file and snapshot before enrollment."));
        }
        history
    }

    fn persist(&self, map: &HashMap<PathBuf, Vec<Snapshot>>) {
        if let Err(error) = self.persist_result(map) {
            tracing::warn!("Persistent undo snapshot was not saved because private storage could not be written: {error}");
        }
    }

    fn persist_result(&self, map: &HashMap<PathBuf, Vec<Snapshot>>) -> std::io::Result<()> {
        let Some(path) = &self.persist_path else {
            return Ok(());
        };
        let persisted = PersistedHistory {
            files: map
                .iter()
                .map(|(key, value)| (key.to_string_lossy().into_owned(), value.clone()))
                .collect(),
        };
        let json = serde_json::to_vec(&persisted).map_err(std::io::Error::other)?;
        path.atomic_write_private(&json)
    }

    #[cfg(test)]
    pub fn depth(&self, path: &Path) -> usize {
        self.inner.lock().unwrap().get(path).map_or(0, Vec::len)
    }
}

fn load(path: &BoundedPath) -> Option<HashMap<PathBuf, Vec<Snapshot>>> {
    let json = path.read_to_string().ok()?;
    let persisted: PersistedHistory = serde_json::from_str(&json).ok()?;
    Some(
        persisted
            .files
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), v))
            .collect(),
    )
}

fn private_history_path(path: &Path) -> std::io::Result<BoundedPath> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Undo storage has no parent directory",
        )
    })?;
    if std::fs::symlink_metadata(parent).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Undo storage must be an actual user-owned directory, not a symbolic link",
        ));
    }
    let mut ancestor = parent;
    while !ancestor.exists() {
        ancestor = ancestor.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Undo storage has no existing ancestor",
            )
        })?;
    }
    let anchor = BoundedFs::open(ancestor)?;
    let relative = parent
        .strip_prefix(ancestor)
        .map_err(std::io::Error::other)?;
    let filesystem = if relative.as_os_str().is_empty() {
        anchor.protect_owner_private()?;
        anchor
    } else {
        anchor.create_private_subdirectory(relative)?
    };
    let filename = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Undo storage has no filename",
        )
    })?;
    let bound = filesystem.bind(Path::new(filename), AccessMode::Write)?;
    if bound.exists()? {
        bound.protect_owner_private()?;
    }
    Ok(bound)
}

/// The setting that keeps the undo history across restarts: on unless its environment
/// variable, or else its value in `config.yaml`, says `0`, `false`, `no` or `off`.
pub const PERSIST_UNDO_KEY: &str = "BIOROUTER_PERSIST_UNDO";

/// `<config>/developer_undo/<hash-of-working-dir>.json`, honoring the
/// `BIOROUTER_PATH_ROOT` test override the rest of the app uses. Returns `None`
/// (in-memory only) when persistence is opted out or no config dir resolves.
fn persist_path_for(working_dir: &Path) -> Option<PathBuf> {
    if let Some(v) = biorouter_sandbox::host_settings::setting_text(PERSIST_UNDO_KEY) {
        let v = v.trim().to_ascii_lowercase();
        if matches!(v.as_str(), "0" | "false" | "no" | "off") {
            return None;
        }
    }
    let base = undo_base_dir()?;
    Some(base.join(format!("{}.json", dir_key(working_dir))))
}

fn undo_base_dir() -> Option<PathBuf> {
    undo_base_dir_in(crate::paths::path_root_override().as_deref())
}

/// The pure core of [`undo_base_dir`]: the config folder resolved the way
/// every app folder is ([`crate::paths::resolve_app_dir`]). ⚠ It read the
/// variable itself and took a blank root literally, as a relative `config/`
/// inside whatever folder the process ran in, usually the person's project.
fn undo_base_dir_in(root_env: Option<&str>) -> Option<PathBuf> {
    crate::paths::resolve_app_dir(root_env, crate::paths::AppDir::Config, || {
        crate::paths::platform_dirs().ok()
    })
    .map(|config| config.join("developer_undo"))
}

/// A stable hash of the (canonicalized when possible) working directory, so
/// different spellings of the same directory share one history file.
fn dir_key(working_dir: &Path) -> String {
    let canonical =
        std::fs::canonicalize(working_dir).unwrap_or_else(|_| working_dir.to_path_buf());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Extract file targets a shell command writes to via redirection, so their
/// pre-command contents can be snapshotted for `undo_edit`.
///
/// Conservative by design — only the unambiguous file-redirect forms:
/// `> f`, `>> f`, `1> f`, `2> f`, `&> f`, `>| f`, including the fused
/// `>f`/`>>f` spellings. It deliberately skips fd-dups (`2>&1`, `>&2`), process
/// substitution (`>(cmd)`), quoted `>` inside string literals, and device
/// sinks (`/dev/null`, `/dev/stdout`, ...). Quoting of the *target* itself is
/// handled (surrounding quotes are stripped); here-docs are out of scope. A
/// missed target simply means no undo entry, never a broken command.
pub fn redirect_targets(command: &str) -> Vec<String> {
    let bytes = command.as_bytes();
    let mut targets = Vec::new();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;

    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\'' if !in_double => {
                in_single = !in_single;
                i += 1;
            }
            b'"' if !in_single => {
                in_double = !in_double;
                i += 1;
            }
            b'>' if !in_single && !in_double => {
                // Consume the run of '>' (handles '>>').
                let mut j = i;
                while j < bytes.len() && bytes[j] == b'>' {
                    j += 1;
                }
                // Optional clobber-override '>|'.
                if j < bytes.len() && bytes[j] == b'|' {
                    j += 1;
                }
                // Skip inter-token whitespace.
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                // '&' => fd-dup (`2>&1`), '(' => process substitution: not files.
                if j < bytes.len() && bytes[j] != b'&' && bytes[j] != b'(' {
                    let quote = matches!(bytes[j], b'"' | b'\'').then_some(bytes[j]);
                    let raw = if let Some(q) = quote {
                        // Quoted target: read to the matching close quote so a
                        // path with spaces survives.
                        let start = j + 1;
                        j = start;
                        while j < bytes.len() && bytes[j] != q {
                            j += 1;
                        }
                        let target = String::from_utf8_lossy(&bytes[start..j]).into_owned();
                        if j < bytes.len() {
                            j += 1; // consume the closing quote
                        }
                        target
                    } else {
                        let start = j;
                        while j < bytes.len() && !is_token_terminator(bytes[j]) {
                            j += 1;
                        }
                        strip_quotes(String::from_utf8_lossy(&bytes[start..j]).as_ref())
                    };
                    if !raw.is_empty() && !is_device(&raw) {
                        targets.push(raw);
                    }
                }
                i = j.max(i + 1);
            }
            _ => i += 1,
        }
    }
    targets
}

fn is_token_terminator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b'|' | b'&' | b';' | b'<' | b'>' | b')' | b'('
    )
}

fn strip_quotes(s: &str) -> String {
    let trimmed = s.trim();
    for q in ['"', '\''] {
        if let Some(inner) = trimmed.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            return inner.to_string();
        }
    }
    trimmed.trim_matches(['"', '\'']).to_string()
}

fn is_device(target: &str) -> bool {
    target == "/dev/null"
        || target == "/dev/stdout"
        || target == "/dev/stderr"
        || target.starts_with("/dev/fd/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    /// Pin the process-global env the persistence tests drive
    /// (`BIOROUTER_PATH_ROOT`, `BIOROUTER_PERSIST_UNDO`) for as long as the
    /// returned guard lives.
    ///
    /// A module-local mutex plus `set_var`/`remove_var` is not enough on two
    /// counts: the values leak out of any test that panics between the set and
    /// the remove, and a module-local mutex serialises only *these* tests while
    /// `BIOROUTER_PATH_ROOT` is read on every config-dir lookup anywhere in the
    /// process. `env_lock` restores the previous values from `Drop` and takes
    /// the same process-wide lock the rest of the workspace's
    /// `BIOROUTER_PATH_ROOT` tests take.
    ///
    /// Values are owned `String`s so the guard does not borrow the caller's
    /// `TempDir`.
    fn scoped_undo_env(root: &Path, persist: Option<&str>) -> env_lock::EnvGuard<'static> {
        env_lock::lock_env([
            (
                "BIOROUTER_PATH_ROOT",
                Some(root.to_string_lossy().into_owned()),
            ),
            ("BIOROUTER_PERSIST_UNDO", persist.map(str::to_owned)),
        ])
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn persistent_history_is_private_from_first_publication_and_repairs_legacy_storage() {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), None);
        let work = TempDir::new().unwrap();
        let target = work.path().join("file.txt");
        std::fs::write(&target, "CURRENT SYNTHETIC CONTENT").unwrap();
        let store = persist_path_for(work.path()).unwrap();
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::set_permissions(
            store.parent().unwrap(),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let old = serde_json::json!({"files": {(target.to_string_lossy().to_string()): ["LEGACY SYNTHETIC SNAPSHOT"]}});
        std::fs::write(&store, serde_json::to_vec(&old).unwrap()).unwrap();
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o644)).unwrap();
        let history = FileHistory::persistent(work.path());
        assert!(history.persist_path.is_some());
        assert_eq!(
            std::fs::metadata(store.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&store).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            history.pop(&target).as_deref(),
            Some("LEGACY SYNTHETIC SNAPSHOT")
        );
        std::fs::remove_file(&store).unwrap();
        let fresh = FileHistory::persistent(work.path());
        fresh.record(&target, "NEW SYNTHETIC SNAPSHOT".to_string());
        assert_eq!(
            std::fs::metadata(&store).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    #[serial]
    fn legacy_workspace_enrollment_keeps_quarantine_and_makes_restore_undoable() {
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), None);
        let work = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let target = work.path().join("file.txt");
        let ungranted = outside.path().join("outside.txt");
        std::fs::write(&target, "CURRENT SYNTHETIC CONTENT").unwrap();
        std::fs::write(&ungranted, "OUTSIDE CANARY").unwrap();
        let store = persist_path_for(work.path()).unwrap();
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        let old = serde_json::json!({"files": {
            (target.to_string_lossy().to_string()): ["LEGACY SYNTHETIC SNAPSHOT"],
            (ungranted.to_string_lossy().to_string()): ["QUARANTINED SYNTHETIC SNAPSHOT"]
        }});
        std::fs::write(&store, serde_json::to_vec(&old).unwrap()).unwrap();
        let filesystem = BoundedFs::open(work.path()).unwrap();
        let history = FileHistory::persistent_for_filesystem(work.path(), &filesystem);
        let bound = filesystem.bind(&target, AccessMode::Write).unwrap();
        let key = bound.try_history_key().unwrap();
        assert_eq!(history.depth(&key), 1);
        assert_eq!(history.depth(&ungranted), 1);
        assert!(history
            .take_persistence_notice()
            .unwrap()
            .contains("without object identities"));
        assert!(history
            .restore_with(
                &key,
                || bound.read_to_string(),
                |content| bound.atomic_write(content.as_bytes())
            )
            .unwrap());
        assert_eq!(bound.read_to_string().unwrap(), "LEGACY SYNTHETIC SNAPSHOT");
        assert!(history
            .restore_with(
                &key,
                || bound.read_to_string(),
                |content| bound.atomic_write(content.as_bytes())
            )
            .unwrap());
        assert_eq!(bound.read_to_string().unwrap(), "CURRENT SYNTHETIC CONTENT");
        assert_eq!(
            std::fs::read_to_string(&ungranted).unwrap(),
            "OUTSIDE CANARY"
        );
        assert!(std::fs::read_to_string(&store)
            .unwrap()
            .contains("QUARANTINED SYNTHETIC SNAPSHOT"));
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn persistent_history_keeps_bound_directory_when_its_name_is_substituted() {
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), None);
        let work = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let history = FileHistory::persistent(work.path());
        let store = persist_path_for(work.path()).unwrap();
        let retained = root.path().join("retained-history");
        std::fs::rename(store.parent().unwrap(), &retained).unwrap();
        std::fs::write(
            outside.path().join(store.file_name().unwrap()),
            "OUTSIDE CANARY",
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), store.parent().unwrap()).unwrap();
        history.record(
            Path::new("synthetic-key"),
            "SYNTHETIC PRIVATE CONTENT".to_string(),
        );
        assert!(
            std::fs::read_to_string(retained.join(store.file_name().unwrap()))
                .unwrap()
                .contains("SYNTHETIC PRIVATE CONTENT")
        );
        assert_eq!(
            std::fs::read_to_string(outside.path().join(store.file_name().unwrap())).unwrap(),
            "OUTSIDE CANARY"
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn symlinked_history_storage_falls_back_to_private_memory_without_chmod_outside() {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), None);
        let work = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        std::fs::set_permissions(outside.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let directory = undo_base_dir().unwrap();
        std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &directory).unwrap();
        let history = FileHistory::persistent(work.path());
        assert!(history.persist_path.is_none());
        assert!(history
            .take_persistence_notice()
            .unwrap()
            .contains("Undo remains available"));
        assert!(history.take_persistence_notice().is_none());
        assert_eq!(
            std::fs::metadata(outside.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn in_memory_push_and_pop_lifo() {
        let h = FileHistory::in_memory();
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("a.txt");
        std::fs::write(&f, "one").unwrap();
        h.snapshot(&f).unwrap();
        std::fs::write(&f, "two").unwrap();
        h.snapshot(&f).unwrap();
        assert_eq!(h.depth(&f), 2);
        assert_eq!(h.pop(&f).as_deref(), Some("two"));
        assert_eq!(h.pop(&f).as_deref(), Some("one"));
        assert_eq!(h.pop(&f), None);
    }

    #[test]
    fn snapshot_of_missing_file_is_empty_string() {
        let h = FileHistory::in_memory();
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("nope.txt");
        h.snapshot(&f).unwrap();
        assert_eq!(h.pop(&f).as_deref(), Some(""));
    }

    #[test]
    fn depth_is_capped() {
        let h = FileHistory::in_memory();
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("hot.txt");
        for n in 0..(MAX_SNAPSHOTS_PER_FILE + 10) {
            std::fs::write(&f, format!("v{n}")).unwrap();
            h.snapshot(&f).unwrap();
        }
        assert_eq!(h.depth(&f), MAX_SNAPSHOTS_PER_FILE);
        // The oldest entries were dropped; the newest is still on top.
        assert_eq!(
            h.pop(&f).as_deref(),
            Some(format!("v{}", MAX_SNAPSHOTS_PER_FILE + 9).as_str())
        );
    }

    #[test]
    #[serial]
    fn persists_across_instances() {
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), None);
        let work = TempDir::new().unwrap();
        let f = work.path().join("keep.txt");
        std::fs::write(&f, "original").unwrap();

        {
            let h = FileHistory::persistent(work.path());
            h.snapshot(&f).unwrap();
        } // dropped — only the on-disk copy survives

        // A fresh instance for the same working dir reloads the stack.
        let h2 = FileHistory::persistent(work.path());
        assert_eq!(h2.pop(&f).as_deref(), Some("original"));
    }

    #[test]
    #[serial]
    fn persistence_opt_out_stays_in_memory() {
        let root = TempDir::new().unwrap();
        let _env = scoped_undo_env(root.path(), Some("0"));
        let work = TempDir::new().unwrap();
        let h = FileHistory::persistent(work.path());
        assert!(h.persist_path.is_none());
    }

    /// The history folder sits under a sandbox root, and a blank root is no
    /// root: the platform's config folder, never a relative `config/` inside
    /// whatever folder the process runs in. Pure, so it sets no variable.
    #[test]
    fn a_blank_root_never_puts_the_history_in_a_relative_folder() {
        assert_eq!(
            undo_base_dir_in(Some("/tmp/undo root")),
            Some(
                PathBuf::from("/tmp/undo root")
                    .join("config")
                    .join("developer_undo")
            )
        );
        let platform = undo_base_dir_in(None);
        for blank in ["", "   ", "\t"] {
            let resolved = undo_base_dir_in(Some(blank));
            assert_eq!(resolved, platform, "root {blank:?}");
            assert!(
                resolved.is_none_or(|dir| dir.is_absolute()),
                "root {blank:?}"
            );
        }
    }

    /// The persistence tests above pin process-global env vars. If one of them
    /// panics — an assertion failure, a `.unwrap()` on a missing file — the
    /// scratch root must not survive the unwind: every later `Paths::*` call in
    /// this process would then resolve into a `TempDir` that has been dropped.
    ///
    /// The panic below is caught, so the stderr backtrace it prints is expected.
    ///
    /// `#[serial]` is load-bearing *here* for a reason the guard cannot cover:
    /// the "before" sample is necessarily read before the lock is acquired, so
    /// without it this test could sample the ambient value while a sibling
    /// persistence test had the variable pinned to its own `TempDir` and then
    /// compare against that dead value. (Observed once in ~14 runs of the full
    /// `developer::` suite before this annotation.) The other two mutators
    /// carry it too, so the three cannot interleave.
    #[test]
    #[serial]
    fn env_is_restored_when_a_persistence_test_panics() {
        let before_root = std::env::var("BIOROUTER_PATH_ROOT").ok();
        let before_optout = std::env::var("BIOROUTER_PERSIST_UNDO").ok();
        let root = TempDir::new().unwrap();

        let outcome = std::panic::catch_unwind(|| {
            let _env = scoped_undo_env(root.path(), Some("0"));
            assert_eq!(
                std::env::var("BIOROUTER_PATH_ROOT").ok().as_deref(),
                root.path().to_str(),
                "the guard must actually pin the variable"
            );
            panic!("simulated assertion failure inside the guarded region");
        });

        assert!(outcome.is_err(), "the panic must propagate");
        assert_eq!(
            std::env::var("BIOROUTER_PATH_ROOT").ok(),
            before_root,
            "BIOROUTER_PATH_ROOT leaked out of a panicking persistence test"
        );
        assert_eq!(
            std::env::var("BIOROUTER_PERSIST_UNDO").ok(),
            before_optout,
            "BIOROUTER_PERSIST_UNDO leaked out of a panicking persistence test"
        );
    }

    #[test]
    fn redirect_targets_basic_forms() {
        assert_eq!(redirect_targets("echo hi > out.txt"), vec!["out.txt"]);
        assert_eq!(redirect_targets("echo hi >> out.log"), vec!["out.log"]);
        assert_eq!(redirect_targets("echo hi>fused.txt"), vec!["fused.txt"]);
        assert_eq!(redirect_targets("cmd 2> err.log"), vec!["err.log"]);
        assert_eq!(redirect_targets("cmd &> all.log"), vec!["all.log"]);
        assert_eq!(redirect_targets("cmd >| clobber.txt"), vec!["clobber.txt"]);
    }

    #[test]
    fn redirect_targets_multiple() {
        assert_eq!(
            redirect_targets("cmd 2>&1 > out.txt; other >> two.txt"),
            vec!["out.txt", "two.txt"]
        );
    }

    #[test]
    fn redirect_targets_skips_non_files() {
        assert!(redirect_targets("cmd 2>&1").is_empty());
        assert!(redirect_targets("cmd >&2").is_empty());
        assert!(redirect_targets("cmd > /dev/null").is_empty());
        assert!(redirect_targets("diff <(a) >(b)").is_empty());
        assert!(redirect_targets("echo no redirect here").is_empty());
    }

    #[test]
    fn redirect_targets_ignores_quoted_gt() {
        assert!(redirect_targets("echo \"a > b\"").is_empty());
        assert!(redirect_targets("echo 'x > y'").is_empty());
        // A real redirect after a quoted one is still found.
        assert_eq!(
            redirect_targets("echo \"a > b\" > real.txt"),
            vec!["real.txt"]
        );
    }

    #[test]
    fn redirect_targets_strips_quotes_on_target() {
        assert_eq!(
            redirect_targets("echo hi > \"sp ace.txt\""),
            vec!["sp ace.txt"]
        );
    }
}
