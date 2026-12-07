//! The verified-file record for Llama Server's model files.
//!
//! A model file is hashed once and its SHA-256 recorded with its size and
//! modification time in `<data>/llamacpp/verified.json`. A later launch trusts
//! the record while the size and modification time are unchanged, so an 18 GiB
//! file is not hashed again on every start.
//!
//! Each record says where the file came from:
//!
//! - `downloaded`: fetched by this version of Biorouter. A file that does not
//!   match its pin is refused, with a sentence naming it and **Download again**.
//! - `found`: a chat model file that was already on the computer before the
//!   record existed. A mismatch is a warning and the model keeps working,
//!   because refusing it would stop a person's chats without notice.
//!
//! An Ollama GGUF layer is never compared with a Hugging Face pin: Ollama
//! publishes its own conversion, and its blob is named `sha256-<digest>` by its
//! own content, so it is checked against the digest in its file name.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The record's file name inside its directory.
pub const VERIFIED_RECORD_FILE: &str = "verified.json";

/// Where a recorded file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOrigin {
    /// Fetched by Biorouter: a mismatch is refused.
    Downloaded,
    /// On the computer before the record existed: a mismatch is a warning.
    Found,
}

/// One hashed file, as recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedFile {
    pub size: u64,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
    pub sha256: String,
    pub origin: FileOrigin,
}

/// Every recorded file, by path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedRecord {
    #[serde(default)]
    pub files: BTreeMap<String, VerifiedFile>,
}

/// What a check of one file against its expected digest found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileVerdict {
    /// The file is the published one.
    Matches,
    /// A downloaded file that is not the published one: never used.
    Refused(String),
    /// A found file that is not the published one: used, with a warning.
    Warned(String),
}

/// The production record's directory, `<data>/llamacpp`.
pub fn verified_dir() -> PathBuf {
    crate::config::paths::Paths::in_data_dir("llamacpp")
}

/// One writer at a time in this process; the file itself is replaced whole.
fn record_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn record_path(dir: &Path) -> PathBuf {
    dir.join(VERIFIED_RECORD_FILE)
}

/// The record in `dir`, or an empty one when there is none or it cannot be read.
pub fn load(dir: &Path) -> VerifiedRecord {
    std::fs::read(record_path(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(dir: &Path, record: &VerifiedRecord) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = record_path(dir);
    let temporary = dir.join(format!("{VERIFIED_RECORD_FILE}.{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &path)
}

/// A path's record key, built from its components so that two spellings of
/// one path (a `/` beside a `\` on Windows, a `.` or a doubled separator) share
/// one record.
fn key(path: &Path) -> String {
    path.components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned()
}

/// The size and modification time a record is keyed on.
fn stamp(path: &Path) -> std::io::Result<(u64, u64, u32)> {
    let metadata = std::fs::metadata(path)?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok((metadata.len(), modified.as_secs(), modified.subsec_nanos()))
}

/// The SHA-256 of a file's contents, lowercase hex, read in 1 MiB blocks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// The record of `path` when it still describes the file: same size and same
/// modification time. `None` when there is no record, or the file changed.
pub fn recorded(dir: &Path, path: &Path) -> Option<VerifiedFile> {
    let (size, secs, nanos) = stamp(path).ok()?;
    load(dir)
        .files
        .get(&key(path))
        .filter(|file| file.size == size && file.mtime_secs == secs && file.mtime_nanos == nanos)
        .cloned()
}

/// The origin a file was last recorded with, whether or not it changed since.
pub fn recorded_origin(dir: &Path, path: &Path) -> Option<FileOrigin> {
    load(dir).files.get(&key(path)).map(|file| file.origin)
}

/// The record of `path`, hashing it first unless the record still describes
/// it. A file recorded before keeps its origin, so a downloaded file that was
/// changed since is still judged as downloaded; a new one takes
/// `origin_if_new`.
pub fn verify(dir: &Path, path: &Path, origin_if_new: FileOrigin) -> std::io::Result<VerifiedFile> {
    if let Some(file) = recorded(dir, path) {
        return Ok(file);
    }
    let (size, mtime_secs, mtime_nanos) = stamp(path)?;
    let sha256 = sha256_file(path)?;
    // A file written while it was hashed is recorded at its new stamp only if
    // the stamp did not move; otherwise the next launch hashes it again.
    let after = stamp(path)?;
    let _guard = record_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut record = load(dir);
    let origin = record
        .files
        .get(&key(path))
        .map(|file| file.origin)
        .unwrap_or(origin_if_new);
    let file = VerifiedFile {
        size,
        mtime_secs,
        mtime_nanos,
        sha256,
        origin,
    };
    if after == (size, mtime_secs, mtime_nanos) {
        record.files.insert(key(path), file.clone());
        save(dir, &record)?;
    }
    Ok(file)
}

/// Records `path` as downloaded by Biorouter now, whatever it was before: a
/// file Biorouter has just fetched is judged as downloaded from now on.
pub fn record_download(dir: &Path, path: &Path) -> std::io::Result<VerifiedFile> {
    forget(dir, path)?;
    verify(dir, path, FileOrigin::Downloaded)
}

/// Removes `path`'s record (a deleted model, or one about to be downloaded
/// again).
pub fn forget(dir: &Path, path: &Path) -> std::io::Result<()> {
    let _guard = record_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut record = load(dir);
    if record.files.remove(&key(path)).is_some() {
        save(dir, &record)?;
    }
    // A warning about the file this record described no longer applies.
    warnings()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(path);
    Ok(())
}

/// The sentence a downloaded file that does not match is refused with.
pub fn refusal_sentence(path: &Path, where_to_download: &str) -> String {
    format!(
        "{} does not match the published file, so Biorouter will not use it. Use Download \
         again in {where_to_download} to replace it.",
        file_name(path)
    )
}

/// The warning a found file that does not match is used with.
pub fn warning_sentence(path: &Path) -> String {
    format!(
        "{} does not match the published one. It still works; Download again replaces it.",
        file_name(path)
    )
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Judges a recorded file against the digest it should have.
pub fn judge(
    path: &Path,
    file: &VerifiedFile,
    expected_sha256: &str,
    where_to_download: &str,
) -> FileVerdict {
    if file.sha256.eq_ignore_ascii_case(expected_sha256) {
        return FileVerdict::Matches;
    }
    match file.origin {
        FileOrigin::Downloaded => FileVerdict::Refused(refusal_sentence(path, where_to_download)),
        FileOrigin::Found => FileVerdict::Warned(warning_sentence(path)),
    }
}

/// Hashes (or reads the record of) `path` and judges it against
/// `expected_sha256`.
pub fn check(
    dir: &Path,
    path: &Path,
    expected_sha256: &str,
    origin_if_new: FileOrigin,
    where_to_download: &str,
) -> std::io::Result<FileVerdict> {
    let file = verify(dir, path, origin_if_new)?;
    Ok(judge(path, &file, expected_sha256, where_to_download))
}

/// The digest an Ollama blob is named by (`sha256-<64 hex>`), lowercase.
pub fn ollama_blob_digest(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let digest = name.strip_prefix("sha256-")?;
    (digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
}

/// Checks an Ollama blob against the digest in its own file name, recording it
/// as found. A blob not named by a digest is not checked (`Matches`).
pub fn check_ollama_blob(dir: &Path, path: &Path) -> std::io::Result<FileVerdict> {
    let Some(digest) = ollama_blob_digest(path) else {
        return Ok(FileVerdict::Matches);
    };
    let file = verify(dir, path, FileOrigin::Found)?;
    if file.sha256.eq_ignore_ascii_case(&digest) {
        Ok(FileVerdict::Matches)
    } else {
        Ok(FileVerdict::Warned(warning_sentence(path)))
    }
}

/// Files a background hash is running for, so one file is hashed once.
fn hashing() -> &'static Mutex<HashSet<PathBuf>> {
    static HASHING: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    HASHING.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Warnings found by background hashes, by path, for the status a row reads.
fn warnings() -> &'static Mutex<BTreeMap<PathBuf, String>> {
    static WARNINGS: OnceLock<Mutex<BTreeMap<PathBuf, String>>> = OnceLock::new();
    WARNINGS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// The warning recorded for `path` in this process, if any.
pub fn warning_for(path: &Path) -> Option<String> {
    warnings()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(path)
        .cloned()
}

/// Notes the outcome of a check for [`warning_for`].
pub fn note_verdict(path: &Path, verdict: &FileVerdict) {
    let mut warnings = warnings()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match verdict {
        FileVerdict::Matches => {
            warnings.remove(path);
        }
        FileVerdict::Warned(sentence) | FileVerdict::Refused(sentence) => {
            warnings.insert(path.to_path_buf(), sentence.clone());
        }
    }
}

/// Hashes `path` on a background thread, once per process, and notes the
/// verdict. `check` runs the hash and judges it. Used for a chat model file
/// that predates the record, which keeps working while it is hashed.
pub fn check_in_background<F>(path: PathBuf, check: F)
where
    F: FnOnce(&Path) -> std::io::Result<FileVerdict> + Send + 'static,
{
    if !hashing()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(path.clone())
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("llamacpp-verify".to_string())
        .spawn(move || {
            match check(&path) {
                Ok(verdict) => {
                    if let FileVerdict::Warned(sentence) | FileVerdict::Refused(sentence) = &verdict
                    {
                        tracing::warn!("{sentence}");
                    }
                    note_verdict(&path, &verdict);
                }
                Err(error) => {
                    tracing::warn!("Could not hash {}: {error}", path.display());
                }
            }
            hashing()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&path);
        });
    if spawned.is_err() {
        tracing::warn!("Could not start the background hash of a model file");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    /// Moves a file's modification time, as a copy or an edit would.
    fn touch_later(path: &Path) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(120);
        file.set_modified(later).unwrap();
    }

    #[test]
    fn a_hash_mismatch_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let path = write(root.path(), "Clef-Flash-Q4_K_M.gguf", b"GGUF published");
        let pin = digest(b"GGUF published");
        assert_eq!(
            check(root.path(), &path, &pin, FileOrigin::Downloaded, "Models").unwrap(),
            FileVerdict::Matches
        );
        // One byte changed, same size, a new modification time (L20).
        std::fs::write(&path, b"GGUF publishee").unwrap();
        touch_later(&path);
        let verdict = check(root.path(), &path, &pin, FileOrigin::Found, "Models").unwrap();
        let FileVerdict::Refused(sentence) = verdict else {
            panic!("a downloaded file that changed must be refused, got {verdict:?}");
        };
        assert!(sentence.contains("Clef-Flash-Q4_K_M.gguf"), "{sentence}");
        assert!(sentence.contains("Download again"), "{sentence}");
        assert!(
            !sentence.contains(&pin),
            "a refusal names no digest: {sentence}"
        );

        // A newly downloaded chat file is judged the same way.
        let chat = write(root.path(), "Qwen3.8-27B-Q4_K_M.gguf", b"not the pin");
        record_download(root.path(), &chat).unwrap();
        assert!(matches!(
            check(root.path(), &chat, &pin, FileOrigin::Found, "Models").unwrap(),
            FileVerdict::Refused(_)
        ));
    }

    #[test]
    fn the_verified_record_skips_rehashing_until_size_or_mtime_change() {
        let root = tempfile::tempdir().unwrap();
        let path = write(root.path(), "model.gguf", b"first contents");
        let first = verify(root.path(), &path, FileOrigin::Downloaded).unwrap();
        assert_eq!(first.sha256, digest(b"first contents"));
        assert_eq!(recorded(root.path(), &path), Some(first.clone()));

        // Rewrite the record's digest by hand: a trusted record is not re-hashed,
        // so the planted digest comes back.
        let mut record = load(root.path());
        record.files.get_mut(&key(&path)).unwrap().sha256 = "planted".to_string();
        save(root.path(), &record).unwrap();
        assert_eq!(
            verify(root.path(), &path, FileOrigin::Downloaded)
                .unwrap()
                .sha256,
            "planted"
        );

        // A new modification time drops the record and the file is hashed again.
        touch_later(&path);
        assert_eq!(recorded(root.path(), &path), None);
        let again = verify(root.path(), &path, FileOrigin::Found).unwrap();
        assert_eq!(again.sha256, digest(b"first contents"));
        assert_eq!(
            again.origin,
            FileOrigin::Downloaded,
            "a file keeps the origin it was first recorded with"
        );

        // A new size does too.
        std::fs::write(&path, b"longer contents now").unwrap();
        assert_eq!(recorded(root.path(), &path), None);
    }

    #[test]
    fn an_existing_chat_model_file_that_does_not_match_warns_and_keeps_working() {
        let root = tempfile::tempdir().unwrap();
        // A file from before the record: it has no entry, so it is found.
        let path = write(root.path(), "Qwen3.8-27B-Q4_K_M.gguf", b"an older upload");
        assert_eq!(recorded_origin(root.path(), &path), None);
        let verdict = check(
            root.path(),
            &path,
            &digest(b"the pinned upload"),
            FileOrigin::Found,
            "Models",
        )
        .unwrap();
        let FileVerdict::Warned(sentence) = verdict else {
            panic!("a found file is warned about, never refused: {verdict:?}");
        };
        assert!(
            sentence.contains("does not match the published one"),
            "{sentence}"
        );
        assert_eq!(recorded_origin(root.path(), &path), Some(FileOrigin::Found));

        note_verdict(&path, &FileVerdict::Warned(sentence.clone()));
        assert_eq!(warning_for(&path), Some(sentence));
        note_verdict(&path, &FileVerdict::Matches);
        assert_eq!(warning_for(&path), None);
    }

    #[test]
    fn an_ollama_layer_is_trusted_by_its_content_address() {
        let root = tempfile::tempdir().unwrap();
        let bytes = b"GGUF an ollama conversion";
        let named = write(root.path(), &format!("sha256-{}", digest(bytes)), bytes);
        assert_eq!(
            check_ollama_blob(root.path(), &named).unwrap(),
            FileVerdict::Matches,
            "a blob whose contents match its own name is trusted, whatever a Hugging Face pin says"
        );
        assert_eq!(
            recorded(root.path(), &named).map(|file| file.origin),
            Some(FileOrigin::Found)
        );

        let wrong = write(
            root.path(),
            &format!("sha256-{}", digest(b"something else")),
            bytes,
        );
        assert!(matches!(
            check_ollama_blob(root.path(), &wrong).unwrap(),
            FileVerdict::Warned(_)
        ));
        assert_eq!(ollama_blob_digest(&root.path().join("model.gguf")), None);
    }

    /// A file recorded under one spelling of its path is found under another:
    /// the sidecar records a download under the path it read from the cache,
    /// and a caller may name the same file with a `/` where Windows wrote a
    /// `\` (as CI's Windows leg did), or with a `.` component.
    #[test]
    fn one_file_has_one_record_however_its_path_is_spelled() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("snapshots").join("rev");
        std::fs::create_dir_all(&folder).unwrap();
        let path = write(&folder, "model.gguf", b"GGUF a download");
        record_download(root.path(), &path).unwrap();

        let slashed = root.path().join("snapshots/rev").join("model.gguf");
        let dotted = root
            .path()
            .join("snapshots")
            .join(".")
            .join("rev")
            .join("model.gguf");
        for spelling in [&slashed, &dotted] {
            assert_eq!(
                recorded_origin(root.path(), spelling),
                Some(FileOrigin::Downloaded),
                "{}",
                spelling.display()
            );
            assert!(recorded(root.path(), spelling).is_some());
        }

        forget(root.path(), &dotted).unwrap();
        assert!(load(root.path()).files.is_empty());
    }

    #[test]
    fn forgetting_a_file_drops_its_record() {
        let root = tempfile::tempdir().unwrap();
        let path = write(root.path(), "a.gguf", b"a");
        verify(root.path(), &path, FileOrigin::Downloaded).unwrap();
        forget(root.path(), &path).unwrap();
        assert!(load(root.path()).files.is_empty());
    }
}
