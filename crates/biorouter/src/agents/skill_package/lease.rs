//! The per-install-id lease every change to a skill folder holds.
//!
//! A sibling of `extension_install::transaction::acquire_package_lease`, with a
//! lock root of its own (`<config>/skill-install-locks/`), so skills and
//! extensions never share a lock. Exactly four functions take it, all in
//! `install.rs`: `install_in` (installs, updates, switches, restores and
//! in-place receipt writes), `remove_in`, `delete_backups_in` (deleting saved
//! copies) and `repair_leftovers` (the start sweep).
//! `only_the_installer_takes_the_lease` (`update_tests.rs`) counts them.
//! Nothing holds the lease while calling one of them, so a try-lock never
//! meets its own holder.
//!
//! The key is the install id within one canonical skills root, so a test's
//! temporary root, or another skills root, never contends with Biorouter's.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::config::paths::Paths;

/// What to do when another process or thread holds the lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contention {
    /// Give up at once: the background engine, which retries at its next run.
    Skip,
    /// Retry for up to this long: a person's door.
    Wait(Duration),
}

impl Contention {
    /// How long a person's door waits for the engine.
    pub const PERSON: Contention = Contention::Wait(Duration::from_secs(10));
}

/// The lease is held elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Biorouter is updating `{0}` right now. Try again in a moment.")]
pub struct LeaseBusy(pub String);

/// A held lease; released when dropped.
#[derive(Debug)]
pub struct Lease {
    file: File,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

fn lock_root() -> PathBuf {
    Paths::config_dir().join("skill-install-locks")
}

fn lock_path(root: &Path, id: &str) -> PathBuf {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    hasher.update([0u8]);
    hasher.update(id.as_bytes());
    lock_root().join(format!("{:x}.lock", hasher.finalize()))
}

/// Take the lease for `id` under `root`.
pub(super) fn acquire(root: &Path, id: &str, contention: Contention) -> anyhow::Result<Lease> {
    let path = lock_path(root, id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    let deadline = match contention {
        Contention::Skip => None,
        Contention::Wait(limit) => Some(Instant::now() + limit),
    };
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(Lease { file }),
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                match deadline {
                    Some(at) if Instant::now() < at => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    _ => return Err(LeaseBusy(id.to_owned()).into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}
