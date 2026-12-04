//! In-process sandbox backend.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use tokio::io::AsyncWriteExt;

use crate::{
    bounded_fs::sandbox_path_error, AccessMode, BoundedFs, ExecOutput, Result, SandboxClient,
    SandboxError, SandboxSpec,
};

/// Runs commands directly on the host as the current user.
///
/// **Isolation is limited**: this backend enforces a workspace path-jail for
/// `read`/`write`/`list` and a wall-clock timeout (killing the child on
/// expiry via `kill_on_drop`), but it does **not** sandbox the process — no
/// namespaces, no cgroups, no capability dropping, and the host environment is
/// inherited except for daemon-private credentials (the spec's `env` is *added*,
/// not a clean slate). It exists as the today-behavior baseline and the migration
/// target for [`crate::DockerSandbox`].
pub struct LocalProcessSandbox {
    spec: SandboxSpec,
    filesystem: std::result::Result<BoundedFs, Arc<io::Error>>,
    /// Folders `write` refuses even inside the workspace (J-P01), joined at
    /// each write by every folder registered with
    /// [`crate::shell_sandbox::protect_from_writes`].
    read_only_roots: Vec<PathBuf>,
}

impl LocalProcessSandbox {
    pub fn new(spec: SandboxSpec) -> Self {
        tracing::warn!(
            workspace = %spec.workspace.display(),
            "LocalProcessSandbox active: tool commands run UNSANDBOXED on the host as the current user"
        );
        let filesystem = BoundedFs::open(&spec.workspace).map_err(Arc::new);
        Self {
            spec,
            filesystem,
            read_only_roots: Vec::new(),
        }
    }

    /// Refuse writes into these folders even inside the workspace.
    pub fn with_read_only_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.read_only_roots = roots;
        self
    }

    /// The read-only folder `path` lies in, if any.
    fn read_only_root_for(&self, path: &Path) -> Option<PathBuf> {
        self.read_only_roots
            .iter()
            .cloned()
            .chain(crate::shell_sandbox::protected_from_writes())
            .find(|root| crate::shell_sandbox::is_beneath(path, root))
    }

    pub fn workspace(&self) -> &Path {
        &self.spec.workspace
    }

    pub fn spec(&self) -> &SandboxSpec {
        &self.spec
    }

    fn filesystem(&self) -> Result<&BoundedFs> {
        self.filesystem
            .as_ref()
            .map_err(|error| SandboxError::Io(io::Error::new(error.kind(), error.to_string())))
    }
}

#[async_trait]
impl SandboxClient for LocalProcessSandbox {
    fn label(&self) -> &'static str {
        "local(unsafe)"
    }

    async fn available(&self) -> bool {
        true
    }

    async fn exec(&self, argv: &[String], stdin: Option<&str>) -> Result<ExecOutput> {
        if argv.is_empty() {
            return Err(SandboxError::Exec("empty argv".into()));
        }
        let mut cmd = tokio::process::Command::new(&argv[0]);
        crate::console::no_console_window(&mut cmd);
        cmd.args(&argv[1..])
            .current_dir(&self.spec.workspace)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for (k, v) in &self.spec.env {
            cmd.env(k, v);
        }
        crate::environment::strip_daemon_private_env(&mut cmd);

        let mut child = cmd.spawn()?;
        if let Some(input) = stdin {
            if let Some(mut si) = child.stdin.take() {
                si.write_all(input.as_bytes()).await?;
                si.shutdown().await.ok();
            }
        } else {
            // Close stdin so programs that read it (e.g. `cat`) don't block forever.
            drop(child.stdin.take());
        }

        match tokio::time::timeout(self.spec.timeout, child.wait_with_output()).await {
            Ok(result) => {
                let out = result?;
                Ok(ExecOutput {
                    stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                    code: out.status.code().unwrap_or(-1),
                    timed_out: false,
                })
            }
            // On timeout the `wait_with_output` future is dropped, which drops the
            // `Child`; `kill_on_drop(true)` then reaps the runaway process.
            Err(_elapsed) => Ok(ExecOutput {
                stdout: String::new(),
                stderr: format!("command timed out after {:?}", self.spec.timeout),
                code: -1,
                timed_out: true,
            }),
        }
    }

    async fn read(&self, guest_path: &str) -> Result<Vec<u8>> {
        self.filesystem()?
            .bind(guest_path, AccessMode::Read)
            .and_then(|path| path.read())
            .map_err(|error| sandbox_path_error(error, guest_path))
    }

    async fn write(&self, guest_path: &str, bytes: &[u8]) -> Result<()> {
        let path = self
            .filesystem()?
            .bind(guest_path, AccessMode::Write)
            .map_err(|error| sandbox_path_error(error, guest_path))?;
        if let Some(root) = self.read_only_root_for(&path.absolute_path()) {
            return Err(SandboxError::Other(format!(
                "{guest_path} is inside {}, which is kept read-only, so it was not written.",
                root.display()
            )));
        }
        path.atomic_write(bytes)
            .map_err(|error| sandbox_path_error(error, guest_path))
    }

    async fn list(&self, guest_dir: &str) -> Result<Vec<String>> {
        self.filesystem()?
            .bind(guest_dir, AccessMode::Read)
            .and_then(|path| path.list())
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| entry.name.to_string_lossy().into_owned())
                    .collect()
            })
            .map_err(|error| sandbox_path_error(error, guest_dir))
    }

    async fn snapshot(&self) -> Result<String> {
        // The workspace dir is the persistence boundary; an identity snapshot
        // returns its path. A copy-on-write tar snapshot is a Phase-4 follow-up.
        Ok(self.spec.workspace.display().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// J-P01: a read-only root inside the workspace refuses an overwrite and a
    /// new file, with a plain sentence, while the rest of the workspace stays
    /// writable.
    #[tokio::test]
    async fn a_write_into_a_read_only_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("skills");
        std::fs::create_dir(&skills).unwrap();
        std::fs::write(skills.join("shipped.md"), "shipped").unwrap();
        let sandbox = LocalProcessSandbox::new(SandboxSpec::new(dir.path()))
            .with_read_only_roots(vec![skills.clone()]);

        let refused = sandbox
            .write("skills/shipped.md", b"changed")
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("kept read-only"), "{refused}");
        assert!(refused.ends_with('.'), "{refused}");
        assert!(sandbox.write("skills/new.md", b"new").await.is_err());
        assert_eq!(
            std::fs::read_to_string(skills.join("shipped.md")).unwrap(),
            "shipped"
        );
        assert!(!skills.join("new.md").exists());

        sandbox.write("notes.md", b"fine").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("notes.md")).unwrap(),
            "fine"
        );
    }
}
