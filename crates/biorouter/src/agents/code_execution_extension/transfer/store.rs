use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

const MAX_CHECKPOINT_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::agents::code_execution_extension) struct TransferBinding {
    pub operation_id: Uuid,
    pub owner: String,
    pub session_incarnation: String,
    pub request_sha256: [u8; 32],
    pub filename: String,
    pub expected_rows: u64,
    pub max_pages: u64,
    pub max_bytes: u64,
}

impl TransferBinding {
    pub(super) fn validate(&self) -> Result<()> {
        let name = self.filename.as_bytes();
        ensure!(
            !name.is_empty()
                && name.len() <= 128
                && name[0].is_ascii_alphanumeric()
                && name
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
                && !name.ends_with(b"."),
            "invalid export filename"
        );
        let stem = self
            .filename
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        ensure!(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit()),
            "reserved export filename"
        );
        ensure!(
            !self.owner.is_empty()
                && self.owner.len() <= 256
                && !self.session_incarnation.is_empty()
                && self.session_incarnation.len() <= 256
                && !self.operation_id.is_nil()
                && self.max_pages > 0
                && self.max_bytes > 0,
            "invalid export binding"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::agents::code_execution_extension) struct TransferCounts {
    pub pages: u64,
    pub rows: u64,
    pub bytes: u64,
}

impl TransferCounts {
    pub(super) fn advance(self, binding: &TransferBinding, rows: u64, bytes: u64) -> Result<Self> {
        let counts = Self {
            pages: self
                .pages
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("export page count overflow"))?,
            rows: self
                .rows
                .checked_add(rows)
                .ok_or_else(|| anyhow::anyhow!("export row count overflow"))?,
            bytes: self
                .bytes
                .checked_add(bytes)
                .ok_or_else(|| anyhow::anyhow!("export byte count overflow"))?,
        };
        counts.validate(binding)?;
        Ok(counts)
    }

    pub(super) fn validate(self, binding: &TransferBinding) -> Result<()> {
        ensure!(
            self.pages <= binding.max_pages
                && self.rows <= binding.expected_rows
                && self.bytes <= binding.max_bytes,
            "export limit exceeded"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(in crate::agents::code_execution_extension) enum FileIdentity {
    #[cfg(unix)]
    Unix { device: u64, inode: u64 },
    Windows {
        volume: u64,
        id: [u8; 16],
        created_ticks: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::agents::code_execution_extension) enum WorkspaceIdentity {
    Unix {
        device: u64,
        inode: u64,
        created_nanos: Option<u128>,
    },
    Windows {
        root: FileIdentity,
        stage: FileIdentity,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::agents::code_execution_extension) enum TransferPhase {
    Staging,
    PublishIntent,
    Published,
    Abandoned,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Checkpoint {
    version: u8,
    binding: TransferBinding,
    pub workspace: WorkspaceIdentity,
    pub counts: TransferCounts,
    pub cursor: Option<Value>,
    pub sha256: [u8; 32],
    pub identity: FileIdentity,
    pub phase: TransferPhase,
}

impl Checkpoint {
    pub(super) fn new(
        binding: TransferBinding,
        workspace: WorkspaceIdentity,
        identity: FileIdentity,
        sha256: [u8; 32],
    ) -> Self {
        Self {
            version: 2,
            binding,
            workspace,
            counts: TransferCounts::default(),
            cursor: None,
            sha256,
            identity,
            phase: TransferPhase::Staging,
        }
    }

    pub(super) fn decode(
        reader: impl std::io::Read,
        binding: &TransferBinding,
        workspace: WorkspaceIdentity,
    ) -> Result<Self> {
        use std::io::Read;
        let mut bytes = Vec::new();
        reader
            .take(MAX_CHECKPOINT_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_CHECKPOINT_BYTES,
            "export checkpoint exceeds limit"
        );
        let checkpoint: Self = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid export checkpoint"))?;
        ensure!(
            checkpoint.version == 2
                && &checkpoint.binding == binding
                && checkpoint.workspace == workspace,
            "export checkpoint binding mismatch"
        );
        checkpoint.counts.validate(binding)?;
        ensure!(
            match checkpoint.phase {
                TransferPhase::Staging => true,
                TransferPhase::Abandoned => checkpoint.cursor.is_none(),
                TransferPhase::PublishIntent | TransferPhase::Published => {
                    checkpoint.counts.rows == binding.expected_rows && checkpoint.cursor.is_none()
                }
            },
            "invalid export publication checkpoint"
        );
        Ok(checkpoint)
    }

    pub(super) fn abandon(&mut self) -> Result<bool> {
        match self.phase {
            TransferPhase::Staging => {
                self.phase = TransferPhase::Abandoned;
                self.cursor = None;
                Ok(true)
            }
            TransferPhase::Abandoned => Ok(false),
            TransferPhase::PublishIntent | TransferPhase::Published => {
                anyhow::bail!("publication may already have succeeded")
            }
        }
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        use std::io::{self, Write};

        struct BoundedBuffer(Vec<u8>);
        impl Write for BoundedBuffer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.len() > MAX_CHECKPOINT_BYTES as usize - self.0.len() {
                    return Err(io::Error::other("export checkpoint exceeds limit"));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut buffer = BoundedBuffer(Vec::new());
        serde_json::to_writer(&mut buffer, self)
            .map_err(|_| anyhow::anyhow!("cannot encode bounded export checkpoint"))?;
        Ok(buffer.0)
    }
}
