use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(super) const DIRECTORY: &str = ".biorouter-shipped";
const OWNERSHIP_MARKER: &str = ".biorouter-asset-root-v1";

struct Asset {
    file_name: &'static str,
    bytes: &'static [u8],
    sha256: &'static str,
}

struct SkillAssets {
    name: &'static str,
    bundle: Option<&'static str>,
    assets: &'static [Asset],
}

const SHIPPED: &[SkillAssets] = &[SkillAssets {
    name: "develop-biorouter-skill",
    bundle: None,
    assets: &[Asset {
        file_name: "supporting-files.md",
        bytes: include_bytes!("develop-biorouter-skill/references/supporting-files.md"),
        sha256: "54d4ece54810fa7571ffa0c69be9aa5c1e1a08dcff2f49e4246c14fb3ee0b8eb",
    }],
}];

pub(super) fn seed(root: &Path) {
    for entry in SHIPPED {
        if let Err(error) = entry.ensure(root) {
            tracing::warn!(
                "failed to seed supporting files for '{}': {error}",
                entry.name
            );
        }
    }
}

pub(super) fn verify(
    root: &Path,
    directory: &Path,
    bundle: Option<&str>,
    name: &str,
) -> Result<Option<Vec<PathBuf>>> {
    SHIPPED
        .iter()
        .find(|entry| {
            entry.bundle == bundle && entry.name == name && entry.directory(root) == directory
        })
        .map(|entry| entry.ensure(root))
        .transpose()
}

impl SkillAssets {
    fn directory(&self, root: &Path) -> PathBuf {
        let parent = self
            .bundle
            .map_or_else(|| root.to_path_buf(), |bundle| root.join(bundle));
        parent.join(self.name)
    }

    fn ensure(&self, root: &Path) -> Result<Vec<PathBuf>> {
        ensure_directory(root)?;
        if let Some(bundle) = self.bundle {
            ensure_directory(&root.join(bundle))?;
        }
        let directory = self.directory(root);
        ensure_directory(&directory)?;
        let directory = directory.join(DIRECTORY);
        ensure_asset_directory(&directory)?;
        self.assets
            .iter()
            .map(|asset| asset.ensure(&directory))
            .collect()
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

fn ensure_directory(path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs::symlink_metadata(path)?
            }
            Err(error) => return Err(error.into()),
        },
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        "invalid shipped skill directory {}",
        path.display()
    );
    Ok(false)
}

fn ensure_asset_directory(path: &Path) -> Result<()> {
    let marker = path.join(OWNERSHIP_MARKER);
    if ensure_directory(path)? {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)?;
    } else {
        let metadata = fs::symlink_metadata(&marker).map_err(|error| {
            anyhow::anyhow!(
                "ownership marker unavailable for {}: {error}",
                path.display()
            )
        })?;
        ensure!(
            metadata.is_file() && !is_link(&metadata) && metadata.len() == 0,
            "invalid ownership marker for {}",
            path.display()
        );
    }
    Ok(())
}

impl Asset {
    fn matches(&self, bytes: &[u8]) -> bool {
        format!("{:x}", Sha256::digest(bytes)) == self.sha256
    }

    fn verify(&self, path: &Path) -> Result<bool> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            metadata.is_file() && !is_link(&metadata),
            "invalid shipped skill asset {}",
            path.display()
        );
        if !metadata.permissions().readonly() || metadata.len() != self.bytes.len() as u64 {
            return Ok(false);
        }

        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && !is_link(&metadata),
            "invalid shipped skill asset {}",
            path.display()
        );
        let mut content = Vec::with_capacity(self.bytes.len());
        file.take(self.bytes.len() as u64 + 1)
            .read_to_end(&mut content)?;
        Ok(metadata.permissions().readonly() && self.matches(&content))
    }

    fn ensure(&self, directory: &Path) -> Result<PathBuf> {
        let path = directory.join(self.file_name);
        if !self.verify(&path)? {
            ensure!(
                self.matches(self.bytes),
                "shipped skill asset digest does not match {}",
                self.file_name
            );
            let mut staged = tempfile::NamedTempFile::new_in(directory)?;
            staged.write_all(self.bytes)?;
            #[cfg(not(windows))]
            set_readonly(staged.as_file())?;
            let installed = staged.persist(&path).map_err(|error| error.error)?;
            // tempfile clears the temporary file's attributes on Windows.
            #[cfg(windows)]
            set_readonly(&installed)?;
            #[cfg(not(windows))]
            drop(installed);
            if !self.verify(&path)? {
                bail!("could not verify shipped skill asset {}", path.display());
            }
        }
        Ok(path)
    }
}

fn set_readonly(file: &fs::File) -> io::Result<()> {
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_install_gains_read_only_verified_assets() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let directory = entry.directory(root.path());
        fs::create_dir(&directory).unwrap();
        let notes = directory.join("my-notes.md");
        fs::write(&notes, b"local notes").unwrap();

        let files = entry.ensure(root.path()).unwrap();

        assert_eq!(fs::read(notes).unwrap(), b"local notes");
        assert_eq!(files.len(), 1);
        assert!(entry.assets[0].verify(&files[0]).unwrap());
    }

    #[test]
    fn existing_unmanaged_directory_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let directory = entry.directory(root.path()).join(DIRECTORY);
        fs::create_dir_all(&directory).unwrap();
        let existing = directory.join(entry.assets[0].file_name);
        fs::write(&existing, b"my notes").unwrap();

        assert!(entry.ensure(root.path()).is_err());
        assert_eq!(fs::read(existing).unwrap(), b"my notes");
        assert!(!directory.join(OWNERSHIP_MARKER).exists());
    }

    #[test]
    fn load_recreates_a_deleted_asset() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let files = entry.ensure(root.path()).unwrap();
        make_writable(&files[0]);
        fs::remove_file(&files[0]).unwrap();

        let verified = verify(
            root.path(),
            &entry.directory(root.path()),
            entry.bundle,
            entry.name,
        )
        .unwrap();

        assert_eq!(verified, Some(files.clone()));
        assert!(entry.assets[0].verify(&files[0]).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn load_rejects_the_digest_of_tampered_read_only_bytes_and_repairs_them() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let files = entry.ensure(root.path()).unwrap();
        make_writable(&files[0]);
        fs::write(&files[0], vec![b'x'; entry.assets[0].bytes.len()]).unwrap();
        set_readonly(&fs::File::open(&files[0]).unwrap()).unwrap();

        assert!(!entry.assets[0].verify(&files[0]).unwrap());
        assert_eq!(entry.ensure(root.path()).unwrap(), files);
        assert!(entry.assets[0].verify(&files[0]).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn assets_still_verify_when_the_seeded_skill_directory_is_read_only() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let files = entry.ensure(root.path()).unwrap();
        let asset_dir = files[0].parent().unwrap();
        set_readonly(&fs::File::open(asset_dir).unwrap()).unwrap();

        let verified = entry.ensure(root.path());

        make_writable(asset_dir);
        assert_eq!(verified.unwrap(), files);
    }

    #[cfg(unix)]
    #[test]
    fn asset_symlink_is_refused_without_modifying_its_target() {
        let root = tempfile::tempdir().unwrap();
        let entry = &SHIPPED[0];
        let files = entry.ensure(root.path()).unwrap();
        fs::remove_file(&files[0]).unwrap();
        let elsewhere = root.path().join("unrelated.md");
        fs::write(&elsewhere, b"private notes").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &files[0]).unwrap();

        assert!(entry.ensure(root.path()).is_err());
        assert_eq!(fs::read(elsewhere).unwrap(), b"private notes");
    }

    fn make_writable(path: &Path) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).unwrap();
    }
}
