use std::path::{Path, PathBuf};

use anyhow::{ensure, Result};
use biorouter_sandbox::bounded_fs::RootIdentity;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::store::{
    FileIdentity, TransferBinding, TransferCounts, TransferPhase, WorkspaceIdentity,
};

#[cfg(windows)]
#[path = "sink_windows_export.rs"]
mod windows_export;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::agents::code_execution_extension) struct TransferReceipt {
    pub operation_id: Uuid,
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub counts: TransferCounts,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::agents::code_execution_extension) struct PublicationProof {
    pub workspace: WorkspaceIdentity,
    pub identity: FileIdentity,
    pub receipt: TransferReceipt,
}

pub(in crate::agents::code_execution_extension) struct TransferSink {
    #[cfg(unix)]
    inner: unix::Sink,
    #[cfg(windows)]
    inner: windows_export::Sink,
}

impl TransferSink {
    /// The caller supplies the absolute, authorized workspace and owns the live
    /// authorization check. Keep this handle for the lifetime of a single writer.
    pub(in crate::agents::code_execution_extension) fn open_verified(
        workspace: &Path,
        binding: TransferBinding,
        approved: RootIdentity,
    ) -> Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                inner: unix::Sink::open(workspace, binding, approved)?,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                inner: windows_export::Sink::open(workspace, binding, approved)?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (workspace, binding, approved);
            anyhow::bail!("confined export storage is unsupported on this platform");
        }
    }

    pub(in crate::agents::code_execution_extension) fn counts(&self) -> TransferCounts {
        #[cfg(any(unix, windows))]
        return self.inner.checkpoint.counts;
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }

    #[cfg(all(test, unix))]
    fn phase(&self) -> TransferPhase {
        self.inner.checkpoint.phase
    }

    pub(in crate::agents::code_execution_extension) fn cursor(&self) -> Option<&Value> {
        #[cfg(any(unix, windows))]
        return self.inner.checkpoint.cursor.as_ref();
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }

    /// Appends page bytes verbatim. The caller validates the page's row count
    /// and cursor against the supplier contract before passing them here.
    pub(in crate::agents::code_execution_extension) fn append_page(
        &mut self,
        bytes: &[u8],
        rows: u64,
        next_cursor: Option<Value>,
    ) -> Result<()> {
        #[cfg(any(unix, windows))]
        return self.inner.append_page(bytes, rows, next_cursor);
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (bytes, rows, next_cursor);
            unreachable!()
        }
    }

    pub(super) fn checkpoint(&self) -> &super::store::Checkpoint {
        #[cfg(any(unix, windows))]
        return &self.inner.checkpoint;
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }

    /// Captures the authenticated workspace and staged file from the open checkpoint.
    pub(in crate::agents::code_execution_extension) fn prepare_publication(
        &self,
    ) -> Result<PublicationProof> {
        #[cfg(any(unix, windows))]
        {
            let checkpoint = self.checkpoint();
            ensure!(
                checkpoint.cursor.is_none() && checkpoint.counts.pages > 0,
                "export is incomplete"
            );
            Ok(PublicationProof {
                workspace: checkpoint.workspace,
                identity: checkpoint.identity,
                receipt: self.inner.receipt()?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }

    /// The caller verifies live read authorization before inspecting the final file.
    /// A missing final file returns false. A substituted file or workspace is an error.
    pub(in crate::agents::code_execution_extension) fn verify_published(
        workspace: &Path,
        binding: &TransferBinding,
        approved: RootIdentity,
        proof: &PublicationProof,
    ) -> Result<bool> {
        binding.validate()?;
        proof.receipt.counts.validate(binding)?;
        ensure!(
            proof.receipt.operation_id == binding.operation_id
                && proof.receipt.path == workspace.join(&binding.filename)
                && proof.receipt.counts.rows == binding.expected_rows,
            "export publication proof does not match the approved operation"
        );
        #[cfg(unix)]
        return unix::verify_published(workspace, approved, &binding.filename, proof);
        #[cfg(windows)]
        return windows_export::verify_published(workspace, approved, &binding.filename, proof);
        #[cfg(not(any(unix, windows)))]
        {
            let _ = approved;
            anyhow::bail!("confined export storage is unsupported on this platform");
        }
    }

    /// Call under live write authorization after persisting the completed receipt.
    /// Retains the lock and terminal checkpoint to prevent reopening as a new export.
    pub(in crate::agents::code_execution_extension) fn cleanup_after_durable_receipt(
        &mut self,
    ) -> Result<()> {
        #[cfg(any(unix, windows))]
        return self.inner.cleanup_after_durable_receipt();
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }

    /// Requires durable cancellation or permanent failure, no unresolved publication
    /// intent in the coordinator, and live write authorization. Close any live sink first.
    pub(in crate::agents::code_execution_extension) fn cleanup_after_durable_abort(
        workspace: &Path,
        binding: &TransferBinding,
        approved: RootIdentity,
    ) -> Result<()> {
        binding.validate()?;
        #[cfg(unix)]
        return unix::cleanup_after_durable_abort(workspace, binding, approved);
        #[cfg(windows)]
        return windows_export::cleanup_after_durable_abort(workspace, binding, approved);
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (workspace, approved);
            anyhow::bail!("confined export storage is unsupported on this platform");
        }
    }

    /// Call after the supplier has reported completion. A recovered intent can
    /// also be finished by calling this method without fetching another page.
    pub(in crate::agents::code_execution_extension) fn publish(
        &mut self,
    ) -> Result<TransferReceipt> {
        #[cfg(any(unix, windows))]
        return self.inner.publish();
        #[cfg(not(any(unix, windows)))]
        unreachable!()
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    use sha2::{Digest, Sha256};

    use super::super::store::Checkpoint;
    use super::*;

    const STAGE: &CStr = c"data";
    const CHECKPOINT: &CStr = c"checkpoint";
    const NEXT_CHECKPOINT: &CStr = c"checkpoint.next";
    const LOCK: &CStr = c"lock";

    pub(super) struct Sink {
        pub(super) checkpoint: Checkpoint,
        binding: TransferBinding,
        root: File,
        approved: RootIdentity,
        directory: File,
        _lock: File,
        data: File,
        digest: Sha256,
        filename: CString,
        directory_name: CString,
        workspace: PathBuf,
        path: PathBuf,
        needs_reopen: bool,
    }

    impl Sink {
        pub(super) fn open(
            workspace: &Path,
            binding: TransferBinding,
            approved: RootIdentity,
        ) -> Result<Self> {
            binding.validate()?;
            let root = open_workspace(workspace)?;
            ensure!(
                root_identity(&root)? == approved,
                "export workspace identity changed"
            );
            let workspace_identity = WorkspaceIdentity::Unix {
                device: approved.device,
                inode: approved.file,
                created_nanos: approved.created_nanos,
            };
            let directory_name =
                CString::new(format!(".biorouter-transfer-{}", binding.operation_id))?;
            match syscall(unsafe {
                libc::mkdirat(root.as_raw_fd(), directory_name.as_ptr(), 0o700)
            }) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let directory = open_at(&root, &directory_name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            ensure_stage_private(&root, &directory)?;
            root.sync_all()?;
            let lock = regular_at(&directory, LOCK, libc::O_RDWR | libc::O_CREAT)?;
            ensure_private(&lock)?;
            fs2::FileExt::try_lock_exclusive(&lock)?;

            let filename = CString::new(binding.filename.as_bytes())?;
            let path = workspace.join(&binding.filename);
            let checkpoint = match optional_regular(&directory, CHECKPOINT, libc::O_RDONLY)? {
                Some(file) => {
                    ensure_private(&file)?;
                    Checkpoint::decode(file, &binding, workspace_identity)?
                }
                None => {
                    let data = match regular_at(
                        &directory,
                        STAGE,
                        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                    ) {
                        Ok(file) => file,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            regular_at(&directory, STAGE, libc::O_RDWR)?
                        }
                        Err(error) => return Err(error.into()),
                    };
                    ensure_private(&data)?;
                    ensure!(data.metadata()?.len() == 0, "unbound export staging file");
                    data.sync_all()?;
                    directory.sync_all()?;
                    let checkpoint = Checkpoint::new(
                        binding.clone(),
                        workspace_identity,
                        identity(&data)?,
                        Sha256::digest([]).into(),
                    );
                    save(&directory, &checkpoint.encode()?)?;
                    checkpoint
                }
            };
            ensure!(
                checkpoint.phase != TransferPhase::Abandoned,
                "export was permanently stopped"
            );
            let (data, digest) = recover_data(&root, &directory, &filename, &checkpoint)?;
            Ok(Self {
                checkpoint,
                binding,
                root,
                approved,
                directory,
                _lock: lock,
                data,
                digest,
                filename,
                directory_name,
                workspace: workspace.to_path_buf(),
                path,
                needs_reopen: false,
            })
        }

        pub(super) fn append_page(
            &mut self,
            bytes: &[u8],
            rows: u64,
            next_cursor: Option<Value>,
        ) -> Result<()> {
            ensure!(
                !self.needs_reopen,
                "reopen export storage after an I/O failure"
            );
            ensure!(
                self.checkpoint.phase == TransferPhase::Staging,
                "export publication already started"
            );
            let mut next = self.checkpoint.clone();
            next.counts = next
                .counts
                .advance(&self.binding, rows, u64::try_from(bytes.len())?)?;
            next.cursor = next_cursor;
            let mut digest = self.digest.clone();
            digest.update(bytes);
            next.sha256 = digest.clone().finalize().into();
            let encoded = next.encode()?;

            self.verify_location()?;
            self.needs_reopen = true;
            self.data.write_all(bytes)?;
            self.data.sync_all()?;
            save(&self.directory, &encoded)?;
            self.checkpoint = next;
            self.digest = digest;
            self.needs_reopen = false;
            Ok(())
        }

        pub(super) fn publish(&mut self) -> Result<TransferReceipt> {
            ensure!(
                !self.needs_reopen,
                "reopen export storage after an I/O failure"
            );
            self.verify_location()?;
            ensure!(
                self.checkpoint.counts.rows == self.binding.expected_rows
                    && self.checkpoint.cursor.is_none(),
                "export is incomplete"
            );
            if self.checkpoint.phase == TransferPhase::Staging {
                self.verify_data()?;
                self.set_phase(TransferPhase::PublishIntent)?;
            }
            if self.checkpoint.phase == TransferPhase::PublishIntent {
                self.verify_data()?;
                let staged = regular_at(&self.directory, STAGE, libc::O_RDONLY)?;
                ensure!(
                    identity(&staged)? == self.checkpoint.identity,
                    "export staging file was replaced"
                );

                // A hard link provides atomic no-replace publication and leaves
                // an inode reference for reconciliation after an interrupted sync.
                match syscall(unsafe {
                    libc::linkat(
                        self.directory.as_raw_fd(),
                        STAGE.as_ptr(),
                        self.root.as_raw_fd(),
                        self.filename.as_ptr(),
                        0,
                    )
                }) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                self.verify_destination()?;
                self.root.sync_all()?;
                self.set_phase(TransferPhase::Published)?;
            }
            self.verify_destination()?;
            self.verify_location()?;
            self.receipt()
        }

        pub(super) fn receipt(&self) -> Result<TransferReceipt> {
            ensure!(
                !self.needs_reopen && self.checkpoint.counts.rows == self.binding.expected_rows,
                "export is incomplete or needs to be reopened"
            );
            self.verify_location()?;
            Ok(TransferReceipt {
                operation_id: self.binding.operation_id,
                path: self.path.clone(),
                sha256: self.checkpoint.sha256,
                counts: self.checkpoint.counts,
            })
        }

        pub(super) fn cleanup_after_durable_receipt(&mut self) -> Result<()> {
            ensure!(
                !self.needs_reopen && self.checkpoint.phase == TransferPhase::Published,
                "export publication is not complete"
            );
            self.verify_location()?;
            self.verify_destination()?;
            if let Some(staged) = optional_regular(&self.directory, STAGE, libc::O_RDONLY)? {
                ensure!(
                    identity(&staged)? == self.checkpoint.identity,
                    "export staging file was replaced"
                );
                unlink(&self.directory, STAGE)?;
            }
            if let Some(temporary) =
                optional_regular(&self.directory, NEXT_CHECKPOINT, libc::O_RDONLY)?
            {
                ensure_private(&temporary)?;
                unlink(&self.directory, NEXT_CHECKPOINT)?;
            }
            self.directory.sync_all()?;
            Ok(())
        }

        fn verify_location(&self) -> Result<()> {
            ensure!(
                root_identity(&open_workspace(&self.workspace)?)? == self.approved,
                "export workspace moved"
            );
            let current = open_at(
                &self.root,
                &self.directory_name,
                libc::O_RDONLY | libc::O_DIRECTORY,
            )?;
            ensure!(
                identity(&current)? == identity(&self.directory)?,
                "export staging directory moved"
            );
            Ok(())
        }

        fn verify_data(&mut self) -> Result<()> {
            verify_contents(&mut self.data, &self.checkpoint)
        }

        fn verify_destination(&self) -> Result<()> {
            let mut file = open_destination(&self.root, &self.filename, self.checkpoint.identity)?;
            verify_contents(&mut file, &self.checkpoint)
        }

        fn set_phase(&mut self, phase: TransferPhase) -> Result<()> {
            let mut next = self.checkpoint.clone();
            next.phase = phase;
            let encoded = next.encode()?;
            self.needs_reopen = true;
            save(&self.directory, &encoded)?;
            self.checkpoint = next;
            self.needs_reopen = false;
            Ok(())
        }
    }

    pub(super) fn cleanup_after_durable_abort(
        workspace: &Path,
        binding: &TransferBinding,
        approved: RootIdentity,
    ) -> Result<()> {
        let root = open_workspace(workspace)?;
        ensure!(
            root_identity(&root)? == approved,
            "export workspace identity changed"
        );
        let name = CString::new(format!(".biorouter-transfer-{}", binding.operation_id))?;
        let directory = match open_at(&root, &name, libc::O_RDONLY | libc::O_DIRECTORY) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        ensure_stage_private(&root, &directory)?;
        let lock = regular_at(&directory, LOCK, libc::O_RDWR)?;
        ensure_private(&lock)?;
        fs2::FileExt::try_lock_exclusive(&lock)?;

        let checkpoint_file = regular_at(&directory, CHECKPOINT, libc::O_RDONLY)?;
        ensure_private(&checkpoint_file)?;
        let workspace_identity = WorkspaceIdentity::Unix {
            device: approved.device,
            inode: approved.file,
            created_nanos: approved.created_nanos,
        };
        let mut checkpoint = Checkpoint::decode(checkpoint_file, binding, workspace_identity)?;
        let changed = checkpoint.abandon()?;
        let data = optional_regular(&directory, STAGE, libc::O_RDONLY)?;
        if let Some(file) = &data {
            ensure_private(file)?;
            ensure!(
                identity(file)? == checkpoint.identity,
                "export staging file was replaced"
            );
        }
        let temporary = optional_regular(&directory, NEXT_CHECKPOINT, libc::O_RDONLY)?;
        if let Some(file) = &temporary {
            ensure_private(file)?;
        }
        let current = open_at(&root, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        ensure!(
            root_identity(&open_workspace(workspace)?)? == approved
                && identity(&current)? == identity(&directory)?,
            "export staging directory moved"
        );
        if changed {
            save(&directory, &checkpoint.encode()?)?;
        } else {
            // A previous process can have renamed the tombstone before the directory sync.
            directory.sync_all()?;
        }
        if let Some(data) = data {
            let current = regular_at(&directory, STAGE, libc::O_RDONLY)?;
            ensure_private(&current)?;
            ensure!(
                identity(&current)? == identity(&data)?,
                "export staging file was replaced"
            );
            unlink(&directory, STAGE)?;
        }
        if !changed && temporary.is_some() {
            unlink(&directory, NEXT_CHECKPOINT)?;
        }
        directory.sync_all()?;
        Ok(())
    }

    fn recover_data(
        root: &File,
        directory: &File,
        filename: &CStr,
        checkpoint: &Checkpoint,
    ) -> Result<(File, Sha256)> {
        let mut data = if checkpoint.phase == TransferPhase::Published {
            open_destination(root, filename, checkpoint.identity)?
        } else {
            regular_at(directory, STAGE, libc::O_RDWR)?
        };
        ensure!(
            identity(&data)? == checkpoint.identity,
            "export file identity changed"
        );
        if checkpoint.phase == TransferPhase::Staging {
            ensure_private(&data)?;
        }
        let size = data.metadata()?.len();
        ensure!(
            size == checkpoint.counts.bytes
                || (checkpoint.phase == TransferPhase::Staging && size > checkpoint.counts.bytes),
            "export file length differs from checkpoint"
        );
        let digest = read_digest(&mut data, checkpoint.counts.bytes)?;
        ensure!(
            <[u8; 32]>::from(digest.clone().finalize()) == checkpoint.sha256,
            "export file digest differs from checkpoint"
        );
        if size > checkpoint.counts.bytes {
            data.set_len(checkpoint.counts.bytes)?;
            data.sync_all()?;
        }
        Ok((data, digest))
    }

    fn ensure_stage_private(root: &File, directory: &File) -> Result<()> {
        let metadata = directory.metadata()?;
        ensure!(
            metadata.uid() == unsafe { libc::geteuid() }
                && metadata.mode() & 0o077 == 0
                && metadata.dev() == root.metadata()?.dev(),
            "export staging directory is not private or on the workspace filesystem"
        );
        Ok(())
    }

    pub(super) fn verify_published(
        workspace: &Path,
        approved: RootIdentity,
        filename: &str,
        proof: &PublicationProof,
    ) -> Result<bool> {
        let root = open_workspace(workspace)?;
        ensure!(
            root_identity(&root)? == approved
                && proof.workspace
                    == (WorkspaceIdentity::Unix {
                        device: approved.device,
                        inode: approved.file,
                        created_nanos: approved.created_nanos,
                    }),
            "export workspace identity changed"
        );
        let name = CString::new(filename)?;
        let mut file = match open_destination(&root, &name, proof.identity) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(false)
            }
            Err(error) => return Err(error),
        };
        let size = proof.receipt.counts.bytes;
        ensure!(
            file.metadata()?.len() == size,
            "export file length differs from receipt"
        );
        let digest: [u8; 32] = read_digest(&mut file, size)?.finalize().into();
        ensure!(
            digest == proof.receipt.sha256 && file.metadata()?.len() == size,
            "export file digest differs from receipt"
        );
        ensure!(
            root_identity(&open_workspace(workspace)?)? == approved,
            "export workspace moved"
        );
        let current = open_destination(&root, &name, proof.identity)?;
        ensure!(
            identity(&current)? == identity(&file)?,
            "export file identity changed"
        );
        Ok(true)
    }

    fn syscall(result: libc::c_int) -> io::Result<libc::c_int> {
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result)
        }
    }

    fn open_workspace(path: &Path) -> Result<File> {
        let mut components = path.components();
        ensure!(
            components.next() == Some(Component::RootDir),
            "workspace path must be absolute"
        );
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let fd = syscall(unsafe { libc::open(c"/".as_ptr(), flags) })?;
        let mut directory = unsafe { File::from_raw_fd(fd) };
        for component in components {
            let Component::Normal(name) = component else {
                anyhow::bail!("invalid workspace path component");
            };
            directory = open_at(&directory, &CString::new(name.as_bytes())?, flags)?;
        }
        Ok(directory)
    }

    fn open_at(directory: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
        let fd = syscall(unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_int,
            )
        })?;
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn regular_at(directory: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
        let file = open_at(directory, name, flags | libc::O_NONBLOCK)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected regular export file",
            ));
        }
        Ok(file)
    }

    fn open_destination(root: &File, name: &CStr, expected: FileIdentity) -> Result<File> {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        syscall(unsafe {
            libc::fstatat(
                root.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        let stat = unsafe { stat.assume_init() };
        #[allow(clippy::unnecessary_cast)]
        let observed = FileIdentity::Unix {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
        };
        ensure!(observed == expected, "export destination already exists");
        let file = regular_at(root, name, libc::O_RDONLY)?;
        ensure!(identity(&file)? == expected, "export destination changed");
        Ok(file)
    }

    fn optional_regular(
        directory: &File,
        name: &CStr,
        flags: libc::c_int,
    ) -> io::Result<Option<File>> {
        match regular_at(directory, name, flags) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn ensure_private(file: &File) -> Result<()> {
        let metadata = file.metadata()?;
        ensure!(
            metadata.uid() == unsafe { libc::geteuid() }
                && metadata.mode() & 0o077 == 0
                && metadata.nlink() == 1,
            "export file is not private"
        );
        Ok(())
    }

    fn root_identity(file: &File) -> io::Result<RootIdentity> {
        let metadata = file.metadata()?;
        let created_nanos = metadata
            .created()
            .ok()
            .and_then(|created| created.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|created| created.as_nanos());
        Ok(RootIdentity {
            device: metadata.dev(),
            file: metadata.ino(),
            created_nanos,
        })
    }

    fn identity(file: &File) -> io::Result<FileIdentity> {
        let metadata = file.metadata()?;
        Ok(FileIdentity::Unix {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn unlink(directory: &File, name: &CStr) -> io::Result<()> {
        syscall(unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) }).map(|_| ())
    }

    fn save(directory: &File, encoded: &[u8]) -> Result<()> {
        match unlink(directory, NEXT_CHECKPOINT) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mut file = regular_at(
            directory,
            NEXT_CHECKPOINT,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        file.write_all(encoded)?;
        file.sync_all()?;
        let fd = directory.as_raw_fd();
        syscall(unsafe { libc::renameat(fd, NEXT_CHECKPOINT.as_ptr(), fd, CHECKPOINT.as_ptr()) })?;
        directory.sync_all()?;
        Ok(())
    }

    fn read_digest(file: &mut File, bytes: u64) -> Result<Sha256> {
        file.seek(SeekFrom::Start(0))?;
        let mut digest = Sha256::new();
        let mut remaining = bytes;
        let mut buffer = [0; 16 * 1024];
        while remaining > 0 {
            let length = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..length])?;
            digest.update(&buffer[..length]);
            remaining -= length as u64;
        }
        Ok(digest)
    }

    fn verify_contents(file: &mut File, checkpoint: &Checkpoint) -> Result<()> {
        ensure!(
            file.metadata()?.len() == checkpoint.counts.bytes,
            "export file length differs from checkpoint"
        );
        let digest: [u8; 32] = read_digest(file, checkpoint.counts.bytes)?
            .finalize()
            .into();
        ensure!(
            digest == checkpoint.sha256,
            "export file digest differs from checkpoint"
        );
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    use sha2::{Digest, Sha256};

    use super::*;

    fn workspace() -> (tempfile::TempDir, PathBuf, TransferBinding) {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        let binding = TransferBinding {
            operation_id: Uuid::new_v4(),
            owner: "bookstore".into(),
            session_incarnation: "inventory-session".into(),
            request_sha256: Sha256::digest(b"inventory fixture").into(),
            filename: "inventory.tsv".into(),
            expected_rows: 2,
            max_pages: 2,
            max_bytes: 32,
        };
        (temporary, path, binding)
    }

    fn open(root: &Path, binding: TransferBinding) -> Result<TransferSink> {
        let approved = biorouter_sandbox::bounded_fs::BoundedFs::open(root)?.identity();
        TransferSink::open_verified(root, binding, approved)
    }

    #[test]
    fn rejects_substituted_workspace_before_creating_staging() {
        let (_temporary, root, binding) = workspace();
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        let approved = biorouter_sandbox::bounded_fs::BoundedFs::open(&root)
            .unwrap()
            .identity();
        assert!(TransferSink::open_verified(&other, binding, approved).is_err());
        assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    }

    fn stage(root: &Path, binding: &TransferBinding) -> PathBuf {
        root.join(format!(".biorouter-transfer-{}/data", binding.operation_id))
    }

    #[test]
    fn resumes_committed_bytes_and_cursor_and_publishes_verbatim() {
        let (_temporary, root, binding) = workspace();
        let cursor = serde_json::json!({"offset": 1});
        let mut sink = open(&root, binding.clone()).unwrap();
        assert!(open(&root, binding.clone()).is_err());
        sink.append_page(b"atlas\t3\r\n", 1, Some(cursor.clone()))
            .unwrap();
        drop(sink);
        OpenOptions::new()
            .append(true)
            .open(stage(&root, &binding))
            .unwrap()
            .write_all(b"uncommitted")
            .unwrap();

        let mut sink = open(&root, binding.clone()).unwrap();
        assert_eq!(sink.cursor(), Some(&cursor));
        assert_eq!(
            sink.counts(),
            TransferCounts {
                pages: 1,
                rows: 1,
                bytes: 9
            }
        );
        assert!(sink.publish().is_err());
        sink.append_page(b"almanac\t1\n", 1, None).unwrap();
        assert!(sink.append_page(b"", 0, None).is_err());
        let proof = sink.prepare_publication().unwrap();
        let approved = biorouter_sandbox::BoundedFs::open(&root)
            .unwrap()
            .identity();
        assert!(!TransferSink::verify_published(&root, &binding, approved, &proof).unwrap());
        assert!(sink.cleanup_after_durable_receipt().is_err());
        let receipt = sink.publish().unwrap();
        assert_eq!(proof.receipt, receipt);
        assert!(TransferSink::verify_published(&root, &binding, approved, &proof).unwrap());
        let expected = b"atlas\t3\r\nalmanac\t1\n";
        assert_eq!(fs::read(&receipt.path).unwrap(), expected);
        assert_eq!(receipt.sha256, <[u8; 32]>::from(Sha256::digest(expected)));
        assert!(stage(&root, &binding).exists());
        sink.cleanup_after_durable_receipt().unwrap();
        sink.cleanup_after_durable_receipt().unwrap();
        assert!(!stage(&root, &binding).exists());
        drop(sink);
        let mut sink = open(&root, binding).unwrap();
        assert!(sink.phase() == TransferPhase::Published);
        assert_eq!(sink.publish().unwrap(), receipt);
    }

    #[test]
    fn abort_cleanup_authenticates_existing_stage_and_recovers_after_tombstone() {
        let (_temporary, root, binding) = workspace();
        let approved = biorouter_sandbox::BoundedFs::open(&root)
            .unwrap()
            .identity();
        TransferSink::cleanup_after_durable_abort(&root, &binding, approved).unwrap();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

        let mut sink = open(&root, binding.clone()).unwrap();
        sink.append_page(b"atlas\t3\n", 1, Some(serde_json::json!("next")))
            .unwrap();
        assert!(TransferSink::cleanup_after_durable_abort(&root, &binding, approved).is_err());
        let data_path = stage(&root, &binding);
        let checkpoint_path = data_path.with_file_name("checkpoint");
        let output = root.join(&binding.filename);
        fs::write(&output, b"existing inventory").unwrap();
        let mut wrong = binding.clone();
        wrong.session_incarnation.push('2');
        let mut tombstone = sink.checkpoint().clone();
        drop(sink);
        assert!(TransferSink::cleanup_after_durable_abort(&root, &wrong, approved).is_err());
        assert!(data_path.exists());

        assert!(tombstone.abandon().unwrap());
        fs::write(&checkpoint_path, tombstone.encode().unwrap()).unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(data_path.with_file_name("checkpoint.next"))
            .unwrap()
            .write_all(b"interrupted scratch")
            .unwrap();
        TransferSink::cleanup_after_durable_abort(&root, &binding, approved).unwrap();
        TransferSink::cleanup_after_durable_abort(&root, &binding, approved).unwrap();
        assert!(!data_path.exists());
        assert!(!data_path.with_file_name("checkpoint.next").exists());
        assert!(checkpoint_path.exists());
        assert!(open(&root, binding).is_err());
        assert_eq!(fs::read(output).unwrap(), b"existing inventory");
    }

    #[test]
    fn reconciles_intent_only_for_the_staged_inode() {
        let (_temporary, root, binding) = workspace();
        let output = root.join(&binding.filename);
        let mut sink = open(&root, binding.clone()).unwrap();
        let bytes = b"atlas\t3\nalmanac\t1\n";
        sink.append_page(bytes, 2, None).unwrap();
        fs::write(&output, bytes).unwrap();
        assert!(sink.publish().is_err());
        assert!(sink.phase() == TransferPhase::PublishIntent);
        assert_eq!(fs::read(&output).unwrap(), bytes);
        drop(sink);

        fs::remove_file(&output).unwrap();
        let approved = biorouter_sandbox::BoundedFs::open(&root)
            .unwrap()
            .identity();
        assert!(TransferSink::cleanup_after_durable_abort(&root, &binding, approved).is_err());
        assert!(stage(&root, &binding).exists());
        fs::hard_link(stage(&root, &binding), &output).unwrap();
        let mut sink = open(&root, binding).unwrap();
        assert!(sink.phase() == TransferPhase::PublishIntent);
        assert_eq!(sink.publish().unwrap().path, output);
    }

    #[test]
    fn rejects_changed_binding_corrupted_bytes_and_symlink_targets() {
        use std::os::unix::fs::symlink;

        let (_temporary, root, binding) = workspace();
        let mut invalid = binding.clone();
        invalid.filename = "../inventory.tsv".into();
        assert!(open(&root, invalid).is_err());
        let mut sink = open(&root, binding.clone()).unwrap();
        sink.append_page(b"atlas\t3\n", 1, None).unwrap();
        assert!(sink.append_page(&[b'x'; 32], 1, None).is_err());
        assert!(sink.append_page(b"x", 2, None).is_err());
        assert!(sink
            .append_page(b"x", 1, Some(Value::String("x".repeat(65_536))))
            .is_err());
        sink.append_page(b"almanac\t1\n", 1, None).unwrap();
        let target = root.join("unrelated");
        fs::write(&target, b"keep").unwrap();
        symlink(&target, root.join(&binding.filename)).unwrap();
        assert!(sink.publish().is_err());
        assert_eq!(fs::read(target).unwrap(), b"keep");
        drop(sink);

        let mut wrong_session = binding.clone();
        wrong_session.session_incarnation.push('2');
        assert!(open(&root, wrong_session).is_err());
        fs::write(stage(&root, &binding), b"atlas\t9\nalmanac\t1\n").unwrap();
        assert!(open(&root, binding).is_err());
    }
}
