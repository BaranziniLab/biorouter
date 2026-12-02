use std::io::{self, Read, Seek, SeekFrom, Write};

use biorouter_sandbox::bounded_fs::{ExportDirectory, ExportFile, ExportFileId};
use sha2::{Digest, Sha256};

use super::super::store::Checkpoint;
use super::*;

const DATA: &str = "data";
const CHECKPOINT: &str = "checkpoint";
const NEXT_CHECKPOINT: &str = "checkpoint.next";
const LOCK: &str = "lock";

pub(super) struct Sink {
    pub(super) checkpoint: Checkpoint,
    binding: TransferBinding,
    root: ExportDirectory,
    stage: ExportDirectory,
    _lock: ExportFile,
    data: Option<ExportFile>,
    digest: Sha256,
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
        let root = ExportDirectory::open_verified(workspace, approved)?;
        let stage = root.private_stage(&format!(".biorouter-transfer-{}", binding.operation_id))?;
        let lock = stage.edit_file(LOCK, true)?;
        let workspace_identity = WorkspaceIdentity::Windows {
            root: identity(root.identity()),
            stage: identity(stage.identity()),
        };
        let checkpoint = match optional(stage.read_file(CHECKPOINT))? {
            Some(mut file) => Checkpoint::decode(file.file(), &binding, workspace_identity)?,
            None => {
                let mut data = stage.edit_file(DATA, true)?;
                ensure!(
                    data.file().metadata()?.len() == 0,
                    "unbound export staging file"
                );
                data.file().sync_all()?;
                let checkpoint = Checkpoint::new(
                    binding.clone(),
                    workspace_identity,
                    identity(data.identity()?),
                    Sha256::digest([]).into(),
                );
                save(&stage, &checkpoint)?;
                checkpoint
            }
        };
        ensure!(
            checkpoint.phase != TransferPhase::Abandoned,
            "export was permanently stopped"
        );
        let mut data = if checkpoint.phase == TransferPhase::Published {
            None
        } else {
            optional(stage.edit_file(DATA, false))?
        };
        let digest = match &mut data {
            Some(file) => {
                let staging = checkpoint.phase == TransferPhase::Staging;
                let digest = verify(file, &checkpoint, staging)?;
                if file.file().metadata()?.len() > checkpoint.counts.bytes {
                    file.file().set_len(checkpoint.counts.bytes)?;
                    file.file().sync_all()?;
                }
                digest
            }
            None => {
                ensure!(
                    checkpoint.phase != TransferPhase::Staging,
                    "export staging file is missing"
                );
                let mut final_file = root.read_file(&binding.filename)?;
                verify(&mut final_file, &checkpoint, false)?
            }
        };
        let path = workspace.join(&binding.filename);
        Ok(Self {
            checkpoint,
            binding,
            root,
            stage,
            _lock: lock,
            data,
            digest,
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
        let data = self
            .data
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("export staging file is missing"))?;
        ensure!(
            identity(data.identity()?) == self.checkpoint.identity,
            "export staging identity changed"
        );

        self.needs_reopen = true;
        data.file().write_all(bytes)?;
        data.file().sync_all()?;
        save_encoded(&self.stage, &encoded)?;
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
        ensure!(
            self.checkpoint.counts.rows == self.binding.expected_rows
                && self.checkpoint.cursor.is_none(),
            "export is incomplete"
        );
        if self.checkpoint.phase == TransferPhase::Staging {
            let data = self
                .data
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("export staging file is missing"))?;
            verify(data, &self.checkpoint, false)?;
            data.file().sync_all()?;
            self.set_phase(TransferPhase::PublishIntent)?;
        }
        if let Some(data) = &mut self.data {
            verify(data, &self.checkpoint, false)?;
            // The rename's result can be uncertain after an interruption. On
            // reopen the intent accepts only the original file ID at either name.
            self.needs_reopen = true;
            self.root.rename_file(data, &self.binding.filename, false)?;
            drop(self.data.take());
            self.needs_reopen = false;
        }
        let mut final_file = self.root.read_file(&self.binding.filename)?;
        verify(&mut final_file, &self.checkpoint, false)?;
        if self.checkpoint.phase != TransferPhase::Published {
            self.set_phase(TransferPhase::Published)?;
        }
        self.receipt()
    }

    pub(super) fn receipt(&self) -> Result<TransferReceipt> {
        ensure!(
            !self.needs_reopen && self.checkpoint.counts.rows == self.binding.expected_rows,
            "export is incomplete or needs to be reopened"
        );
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
        let mut final_file = self.root.read_file(&self.binding.filename)?;
        verify(&mut final_file, &self.checkpoint, false)?;
        self.stage.remove_private_file(NEXT_CHECKPOINT)?;
        Ok(())
    }

    fn set_phase(&mut self, phase: TransferPhase) -> Result<()> {
        let mut next = self.checkpoint.clone();
        next.phase = phase;
        let encoded = next.encode()?;
        self.needs_reopen = true;
        save_encoded(&self.stage, &encoded)?;
        self.checkpoint = next;
        self.needs_reopen = false;
        Ok(())
    }
}

fn identity(file: ExportFileId) -> FileIdentity {
    FileIdentity::Windows {
        volume: file.volume,
        id: file.id,
        created_ticks: file.created_ticks,
    }
}

pub(super) fn cleanup_after_durable_abort(
    workspace: &Path,
    binding: &TransferBinding,
    approved: RootIdentity,
) -> Result<()> {
    let root = ExportDirectory::open_verified(workspace, approved)?;
    let stage_name = format!(".biorouter-transfer-{}", binding.operation_id);
    let Some(stage) = optional(root.existing_private_stage(&stage_name))? else {
        return Ok(());
    };
    let _lock = stage.edit_file(LOCK, false)?;
    let workspace_identity = WorkspaceIdentity::Windows {
        root: identity(root.identity()),
        stage: identity(stage.identity()),
    };
    let mut checkpoint = {
        let mut file = stage.read_file(CHECKPOINT)?;
        Checkpoint::decode(file.file(), binding, workspace_identity)?
    };
    let changed = checkpoint.abandon()?;
    let data = optional(stage.edit_file(DATA, false))?;
    if let Some(file) = &data {
        ensure!(
            identity(file.identity()?) == checkpoint.identity,
            "export staging file was replaced"
        );
    }
    if changed {
        save(&stage, &checkpoint)?;
    } else {
        stage.remove_private_file(NEXT_CHECKPOINT)?;
    }
    if let Some(file) = data {
        stage.remove_open_private_file(file)?;
    }
    Ok(())
}

pub(super) fn verify_published(
    workspace: &Path,
    approved: RootIdentity,
    filename: &str,
    proof: &PublicationProof,
) -> Result<bool> {
    let root = ExportDirectory::open_verified_read(workspace, approved)?;
    ensure!(
        matches!(proof.workspace, WorkspaceIdentity::Windows { root: expected, .. }
        if identity(root.identity()) == expected),
        "export workspace identity changed"
    );
    let Some(mut file) = optional(root.read_file(filename))? else {
        return Ok(false);
    };
    verify_export(
        &mut file,
        proof.identity,
        proof.receipt.counts.bytes,
        proof.receipt.sha256,
        false,
    )?;
    Ok(true)
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn verify(file: &mut ExportFile, checkpoint: &Checkpoint, allow_trailing: bool) -> Result<Sha256> {
    verify_export(
        file,
        checkpoint.identity,
        checkpoint.counts.bytes,
        checkpoint.sha256,
        allow_trailing,
    )
}

fn verify_export(
    file: &mut ExportFile,
    expected: FileIdentity,
    bytes: u64,
    sha256: [u8; 32],
    allow_trailing: bool,
) -> Result<Sha256> {
    ensure!(
        identity(file.identity()?) == expected,
        "export file identity changed"
    );
    let handle = file.file();
    let size = handle.metadata()?.len();
    ensure!(
        size == bytes || (allow_trailing && size > bytes),
        "export length differs from checkpoint"
    );
    handle.seek(SeekFrom::Start(0))?;
    let mut digest = Sha256::new();
    let mut reader = handle.take(bytes);
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    ensure!(
        reader.limit() == 0 && <[u8; 32]>::from(digest.clone().finalize()) == sha256,
        "export digest differs from checkpoint"
    );
    ensure!(
        identity(file.identity()?) == expected,
        "export file identity changed during verification"
    );
    Ok(digest)
}

// The file flush precedes the atomic checkpoint rename. The protocol recovers
// after a daemon restart while Windows is running. It makes no volume-flush claim.
fn save(stage: &ExportDirectory, checkpoint: &Checkpoint) -> Result<()> {
    save_encoded(stage, &checkpoint.encode()?)
}

fn save_encoded(stage: &ExportDirectory, encoded: &[u8]) -> Result<()> {
    let mut temporary = stage.edit_file(NEXT_CHECKPOINT, true)?;
    temporary.file().set_len(0)?;
    temporary.file().write_all(encoded)?;
    temporary.file().sync_all()?;
    stage.rename_file(&temporary, CHECKPOINT, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use biorouter_sandbox::BoundedFs;

    use super::*;

    const PAGE: &[u8] = b"atlas\t3\r\n";
    const TAIL: &[u8] = b"almanac\t1\n";

    fn fixture() -> (tempfile::TempDir, PathBuf, TransferBinding, RootIdentity) {
        let temporary = tempfile::tempdir().unwrap();
        let workspace = temporary.path().canonicalize().unwrap();
        let approved = BoundedFs::open(&workspace).unwrap().identity();
        let binding = TransferBinding {
            operation_id: Uuid::new_v4(),
            owner: "bookstore".into(),
            session_incarnation: "inventory-session".into(),
            request_sha256: [3; 32],
            filename: "inventory.tsv".into(),
            expected_rows: 2,
            max_pages: 2,
            max_bytes: 32,
        };
        (temporary, workspace, binding, approved)
    }

    #[test]
    fn restart_truncates_uncommitted_bytes_and_resumes_at_the_saved_cursor() {
        let (_temporary, workspace, binding, approved) = fixture();
        let cursor = serde_json::json!({"offset": 1});
        let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(PAGE, 1, Some(cursor.clone())).unwrap();
        assert!(Sink::open(&workspace, binding.clone(), approved).is_err());
        let file = sink.data.as_mut().unwrap().file();
        file.write_all(b"uncommitted").unwrap();
        file.sync_all().unwrap();
        drop(sink);

        let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
        assert_eq!(sink.checkpoint.cursor, Some(cursor));
        assert_eq!(sink.checkpoint.counts.bytes, PAGE.len() as u64);
        assert!(sink.publish().is_err());
        sink.append_page(TAIL, 1, None).unwrap();
        let receipt = sink.publish().unwrap();
        let bytes = [PAGE, TAIL].concat();
        assert_eq!(receipt.counts.rows, 2);
        assert_eq!(receipt.sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
        assert_eq!(fs::read(&receipt.path).unwrap(), bytes);
        drop(sink);
        let mut sink = Sink::open(&workspace, binding, approved).unwrap();
        assert_eq!(sink.publish().unwrap(), receipt);
    }

    #[test]
    fn abort_cleanup_resumes_a_tombstone_without_touching_the_final_name() {
        let (_temporary, workspace, binding, approved) = fixture();
        TransferSink::cleanup_after_durable_abort(&workspace, &binding, approved).unwrap();
        assert_eq!(fs::read_dir(&workspace).unwrap().count(), 0);

        let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(PAGE, 1, Some(serde_json::json!("next")))
            .unwrap();
        let stage = workspace.join(format!(".biorouter-transfer-{}", binding.operation_id));
        let output = workspace.join(&binding.filename);
        fs::write(&output, b"existing inventory").unwrap();
        assert!(TransferSink::cleanup_after_durable_abort(&workspace, &binding, approved).is_err());
        let mut tombstone = sink.checkpoint.clone();
        assert!(tombstone.abandon().unwrap());
        save(&sink.stage, &tombstone).unwrap();
        drop(sink);

        let mut wrong = binding.clone();
        wrong.owner.push('2');
        assert!(TransferSink::cleanup_after_durable_abort(&workspace, &wrong, approved).is_err());
        assert!(stage.join(DATA).exists());
        TransferSink::cleanup_after_durable_abort(&workspace, &binding, approved).unwrap();
        TransferSink::cleanup_after_durable_abort(&workspace, &binding, approved).unwrap();
        assert!(!stage.join(DATA).exists());
        assert!(stage.join(CHECKPOINT).exists());
        assert!(Sink::open(&workspace, binding, approved).is_err());
        assert_eq!(fs::read(output).unwrap(), b"existing inventory");
    }

    #[test]
    fn intent_recovers_on_either_side_of_the_rename() {
        for rename_before_restart in [false, true] {
            let (_temporary, workspace, binding, approved) = fixture();
            let bytes = [PAGE, TAIL].concat();
            let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
            sink.append_page(&bytes, 2, None).unwrap();
            sink.set_phase(TransferPhase::PublishIntent).unwrap();
            if rename_before_restart {
                sink.root
                    .rename_file(sink.data.as_ref().unwrap(), &binding.filename, false)
                    .unwrap();
            }
            drop(sink);
            assert!(
                TransferSink::cleanup_after_durable_abort(&workspace, &binding, approved).is_err()
            );

            let mut sink = Sink::open(&workspace, binding, approved).unwrap();
            assert!(sink.checkpoint.phase == TransferPhase::PublishIntent);
            let receipt = sink.publish().unwrap();
            assert_eq!(fs::read(&receipt.path).unwrap(), bytes);
        }
    }

    #[test]
    fn never_replaces_or_accepts_a_foreign_file_with_identical_bytes() {
        let (_temporary, workspace, binding, approved) = fixture();
        let output = workspace.join(&binding.filename);
        let bytes = [PAGE, TAIL].concat();
        let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(&bytes, 2, None).unwrap();
        fs::write(&output, &bytes).unwrap();
        assert!(sink.publish().is_err());
        assert_eq!(fs::read(&output).unwrap(), bytes);
        drop(sink);

        let stage = workspace.join(format!(".biorouter-transfer-{}", binding.operation_id));
        fs::remove_file(stage.join(DATA)).unwrap();
        assert!(Sink::open(&workspace, binding, approved).is_err());
        assert_eq!(fs::read(output).unwrap(), bytes);
    }

    #[test]
    fn publication_proof_checks_creation_identity_and_cleanup_keeps_terminal_checkpoint() {
        let (_temporary, workspace, binding, approved) = fixture();
        let mut sink = TransferSink::open_verified(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(&[PAGE, TAIL].concat(), 2, None).unwrap();
        let proof = sink.prepare_publication().unwrap();
        assert!(!TransferSink::verify_published(&workspace, &binding, approved, &proof).unwrap());
        assert!(sink.cleanup_after_durable_receipt().is_err());
        let receipt = sink.publish().unwrap();
        assert_eq!(proof.receipt, receipt);
        assert!(TransferSink::verify_published(&workspace, &binding, approved, &proof).unwrap());

        let mut changed = proof;
        let FileIdentity::Windows { created_ticks, .. } = &mut changed.identity;
        *created_ticks ^= 1;
        assert!(TransferSink::verify_published(&workspace, &binding, approved, &changed).is_err());

        drop(sink.inner.stage.edit_file(NEXT_CHECKPOINT, true).unwrap());
        sink.cleanup_after_durable_receipt().unwrap();
        sink.cleanup_after_durable_receipt().unwrap();
        assert!(optional(sink.inner.stage.read_file(NEXT_CHECKPOINT))
            .unwrap()
            .is_none());
        drop(sink);
        let mut sink = TransferSink::open_verified(&workspace, binding, approved).unwrap();
        assert_eq!(sink.publish().unwrap(), receipt);
    }

    #[test]
    fn refuses_substituted_workspace_and_hard_linked_stage() {
        let (_temporary, workspace, binding, approved) = fixture();
        let other = workspace.join("other");
        fs::create_dir(&other).unwrap();
        assert!(Sink::open(&other, binding.clone(), approved).is_err());
        assert_eq!(fs::read_dir(other).unwrap().count(), 0);

        let mut sink = Sink::open(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(PAGE, 1, None).unwrap();
        drop(sink);
        let stage = workspace.join(format!(".biorouter-transfer-{}", binding.operation_id));
        fs::hard_link(stage.join(DATA), workspace.join("alias.tsv")).unwrap();
        assert!(Sink::open(&workspace, binding, approved).is_err());
    }
}
