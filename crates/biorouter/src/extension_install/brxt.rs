//! Reading a `.brxt` bundle: validate its shape, parse its manifest, extract it,
//! and build its Python environment.
//!
//! This is the one implementation of "what is in this bundle", shared by
//! [`super::transaction::ExtensionInstallTransaction`] and therefore by the CLI,
//! the daemon and any agent tool. It was previously a private copy inside
//! `biorouter-cli`, with a second copy in the Electron main process; the CLI's
//! copy is gone and this is what replaced it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, ensure, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

use super::archive::{CheckedArchive, MAX_ARCHIVE_BYTES};
use super::pinning::BundleLock;
use crate::conversation::message::SecretKeyRequest;

/// One environment value an extension declares in its manifest.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct BrxtEnvVar {
    pub key: String,
    #[serde(default)]
    pub required: bool,
    /// Whether a machine-wide value of the same name should be reused.
    #[serde(default)]
    pub auto_propagate: bool,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub description: String,
    /// Whether the value is a credential. **This is the only thing that decides
    /// whether a value may be written to `config.yaml`**: a secret goes to the
    /// OS credential store and only its key name is recorded beside the config.
    #[serde(default)]
    pub secret: bool,
}

impl BrxtEnvVar {
    pub(super) fn has_stored_secret(&self) -> bool {
        self.secret && secret_already_stored(&self.key)
    }

    /// The card field for this variable. Carries the name, a label and help
    /// text — never a value, and never the `default`, because a card that
    /// pre-filled a secret would be showing the user something the surface had
    /// to read back out of the keyring first.
    pub fn as_key_request(&self) -> SecretKeyRequest {
        SecretKeyRequest {
            key: self.key.clone(),
            label: self.key.clone(),
            description: (!self.description.is_empty()).then(|| self.description.clone()),
            required: self.required,
            hint: None,
        }
    }
}

/// A bundle's `manifest.json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BrxtManifest {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub version: String,
    pub entry_point: String,
    pub repository: String,
    #[serde(default)]
    pub tools_count: Option<u32>,
    #[serde(default)]
    pub env_vars: Vec<BrxtEnvVar>,
}

impl BrxtManifest {
    /// The variables the bundle cannot run without.
    pub fn required_vars(&self) -> impl Iterator<Item = &BrxtEnvVar> {
        self.env_vars.iter().filter(|v| v.required)
    }

    /// The declared variables still missing once `supplied` is applied.
    ///
    /// A value already in the credential store counts as supplied — an install
    /// that re-asks for a passcode the machine already holds is an install that
    /// trains the user to paste secrets they did not need to.
    pub fn unmet_requirements(&self, supplied: &HashMap<String, String>) -> Vec<&BrxtEnvVar> {
        self.required_vars()
            .filter(|v| !supplied.contains_key(&v.key) && !v.has_stored_secret())
            .collect()
    }
}

/// Whether the credential store already holds `key`.
///
/// The value is fetched and **immediately dropped**: nothing outside the store
/// ever learns what it is, only that it exists. A read failure reads as absent,
/// which is the direction that asks the user rather than the direction that
/// registers an extension that cannot authenticate.
pub fn secret_already_stored(key: &str) -> bool {
    crate::config::Config::global()
        .get_secret::<String>(key)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

/// A bundle a caller may read a manifest out of, extract, or refuse.
pub struct BrxtBundle {
    manifest: BrxtManifest,
    /// The archive, read once and checked by the one entry rule. The manifest
    /// above was parsed from it and [`Self::extract_to`] writes it, so the
    /// manifest that was checked is the one installed.
    archive: CheckedArchive,
    skills: Vec<BundledSkill>,
}

/// A skill shipped inside a bundle, as `skills/<slug>/SKILL.md`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BundledSkill {
    pub slug: String,
    pub name: String,
    pub description: String,
}

/// A `.brxt` file read once: the SHA-256 of every byte, and those same bytes
/// for [`BrxtBundle`] to check and extract.
///
/// ⚠ An install that reports or pins an archive by its digest opens THESE
/// bytes, never the path again. Hashing the path and then opening it read the
/// file twice, so a file replaced between the reads installed bytes nobody
/// approved under the digest of bytes somebody did.
pub struct BrxtFile {
    /// `None` when the file is larger than `bound`: the digest still names it,
    /// and [`Self::open`] refuses it.
    bytes: Option<Vec<u8>>,
    sha256: String,
    /// The most bytes a bundle may have: [`MAX_ARCHIVE_BYTES`], the bound
    /// [`CheckedArchive::read`] holds a path to, outside a test.
    bound: u64,
}

impl BrxtFile {
    /// Read `path` in one pass, hashing every byte and keeping them while they
    /// fit the bundle bound.
    pub fn read(path: &Path) -> Result<Self> {
        Self::read_within(path, MAX_ARCHIVE_BYTES)
    }

    /// [`Self::read`] against `bound`, so a test can reach the bound with a
    /// small file. A file of exactly `bound` bytes fits, as it does for
    /// [`CheckedArchive::read`].
    fn read_within(path: &Path, bound: u64) -> Result<Self> {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        let (sha256, bytes) = read_and_hash(path, Some(bound))?;
        Ok(Self {
            bytes,
            sha256,
            bound,
        })
    }

    /// The lowercase hex SHA-256 of the file as it was read.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Check the bytes that were hashed as a bundle, without reading the file
    /// again. These are the checks [`BrxtBundle::open`] runs on a path: both
    /// hand their archive to `BrxtBundle::from_archive`, the one place a
    /// bundle's checks run.
    pub fn open(self) -> Result<BrxtBundle> {
        let Some(bytes) = self.bytes else {
            bail!("The bundle is larger than {} bytes", self.bound);
        };
        BrxtBundle::from_archive(CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES)?)
    }
}

/// The lowercase hex SHA-256 of the file at `path`, read in pieces and kept
/// nowhere.
pub fn file_sha256(path: &Path) -> Result<String> {
    Ok(read_and_hash(path, None)?.0)
}

/// One pass over `path`: its SHA-256 and, with `keep_within`, its bytes while
/// there are no more than that many.
fn read_and_hash(path: &Path, keep_within: Option<u64>) -> Result<(String, Option<Vec<u8>>)> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut bytes = keep_within.map(|_| Vec::new());
    let bound = keep_within.unwrap_or(0);
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        let chunk = &buffer[..read];
        hasher.update(chunk);
        if bytes
            .as_ref()
            .is_some_and(|kept| (kept.len() + read) as u64 > bound)
        {
            bytes = None;
        }
        if let Some(kept) = bytes.as_mut() {
            kept.extend_from_slice(chunk);
        }
    }
    Ok((format!("{:x}", hasher.finalize()), bytes))
}

impl BrxtBundle {
    /// Whether this bundle ships its own `uv.lock` (OP-P0-11), read off the
    /// archive [`Self::extract_to`] writes.
    pub fn lock(&self) -> BundleLock {
        BundleLock::of(&self.archive)
    }

    /// Read `path` once and validate it, returning a friendly message if it is
    /// not a bundle. The checks are `from_archive`'s, the same ones an
    /// install runs on the bytes it hashed ([`BrxtFile::open`]); this adds
    /// none of its own. Their four structural checks and the required-field
    /// list mirror the desktop validator exactly: a bundle the GUI accepts and
    /// the CLI refuses (or the reverse) is a bug report nobody can reproduce.
    pub fn open(path: &Path) -> Result<Self> {
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        // The one read of the file. `from_archive`'s checks and the
        // extraction use this map (`archive` module docs), and the entry rule
        // has already refused the whole bundle if any name is not one plain
        // path.
        Self::from_archive(CheckedArchive::read(path)?)
    }

    /// The one place a bundle's checks run, over an archive already read.
    /// [`Self::open`] reads a path into it and [`BrxtFile::open`] the bytes it
    /// hashed; neither checks anything of its own, so a check added here holds
    /// for both.
    fn from_archive(archive: CheckedArchive) -> Result<Self> {
        let names: Vec<&str> = archive
            .entries()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();

        for (present, missing) in [
            (archive.file("manifest.json").is_some(), "manifest.json"),
            (
                names.iter().any(|n| n.eq_ignore_ascii_case("readme.md")),
                "README.md",
            ),
            (names.contains(&"pyproject.toml"), "pyproject.toml"),
            (
                names.iter().any(|n| n.starts_with("src/")),
                "src/ directory",
            ),
        ] {
            if !present {
                bail!("Missing {missing}: not a valid .brxt bundle");
            }
        }

        let manifest: BrxtManifest = {
            let entry = archive
                .file("manifest.json")
                .ok_or_else(|| anyhow!("Could not read manifest.json"))?;
            let text = std::str::from_utf8(&entry.data)
                .map_err(|e| anyhow!("Could not read manifest.json: {}", e))?;
            let manifest =
                serde_json::from_str(text).map_err(|e| anyhow!("Invalid manifest.json: {}", e))?;
            check_host_version(&entry.data)?;
            manifest
        };
        if manifest.name.trim().is_empty() {
            bail!("manifest.json missing required field: \"name\"");
        }
        validate_extension_name(&manifest.name)?;
        if manifest.entry_point.trim().is_empty() {
            bail!("manifest.json missing required field: \"entry_point\"");
        }

        let skills = read_bundled_skills(&archive);
        Ok(Self {
            manifest,
            archive,
            skills,
        })
    }

    pub fn manifest(&self) -> &BrxtManifest {
        &self.manifest
    }

    pub fn skills(&self) -> &[BundledSkill] {
        &self.skills
    }

    /// Extract every entry under `dest` from the map the bundle's checks ran
    /// over (`from_archive`, reached through [`Self::open`] or
    /// [`BrxtFile::open`]), refusing any entry whose path would leave it, and
    /// refusing the install when a file on disk is not the entry that was
    /// checked ([`CheckedArchive::extract_to`]).
    pub fn extract_to(&self, dest: &Path) -> Result<()> {
        self.archive.extract_to(dest)
    }
}

/// Check the optional minimum Biorouter version declared in the candidate
/// manifest. Only a complete version is a floor. A value that is not a string
/// or not a complete version (a number, `null`, `"1.2"`) is treated as absent,
/// with one log line, because releases without this check ignore the field and
/// it must never refuse an install they make.
pub fn check_host_version(manifest_json: &[u8]) -> Result<()> {
    let manifest: serde_json::Value = serde_json::from_slice(manifest_json)
        .map_err(|error| anyhow!("Invalid manifest.json: {error}"))?;
    let Some(declared) = manifest.get("minimum_biorouter_version") else {
        return Ok(());
    };
    let Some(floor) = declared
        .as_str()
        .and_then(|minimum| Version::parse(minimum).ok())
    else {
        tracing::warn!(
            "Ignoring minimum_biorouter_version in manifest.json: it is not a complete version"
        );
        return Ok(());
    };
    let running = Version::parse(env!("CARGO_PKG_VERSION"))?;
    ensure!(
        !running.cmp_precedence(&floor).is_lt(),
        "This extension requires Biorouter {floor} or later. You are running Biorouter {running}."
    );
    Ok(())
}

fn read_bundled_skills(archive: &CheckedArchive) -> Vec<BundledSkill> {
    let mut skills = Vec::new();
    for entry in archive.entries() {
        let Some(slug) = entry
            .name
            .strip_prefix("skills/")
            .and_then(|rest| rest.strip_suffix("/SKILL.md"))
        else {
            continue;
        };
        if slug.is_empty() || slug.contains('/') || entry.is_dir {
            continue;
        }
        let Ok(body) = std::str::from_utf8(&entry.data) else {
            continue;
        };
        if let Some((skill_name, description)) = skill_frontmatter(body) {
            skills.push(BundledSkill {
                slug: slug.to_string(),
                name: skill_name,
                description,
            });
        }
    }
    skills.sort_by(|a, b| a.slug.cmp(&b.slug));
    skills
}

/// `name:` and `description:` out of a `SKILL.md` YAML frontmatter block.
///
/// Line-wise rather than by byte offset: the body is author-supplied text that
/// routinely carries non-ASCII, and slicing a `&str` at a found index panics if
/// the index lands inside a UTF-8 character.
fn skill_frontmatter(body: &str) -> Option<(String, String)> {
    let mut lines = body.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let (mut name, mut description) = (None, None);
    for line in lines {
        if line.trim() == "---" {
            return Some((name?, description.unwrap_or_default()));
        }
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        } else if let Some(v) = line.strip_prefix("description:") {
            description = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    None
}

/// Whether `uv` — which every `.brxt` needs to build its environment — is here.
///
/// A probe that TIMED OUT counts as available: it did not disprove `uv`, and
/// refusing the install would assert an absence nobody established. The install
/// itself will fail loudly and accurately if `uv` really is missing, which is a
/// better error than a confident refusal built on an unanswered probe.
pub fn uv_available() -> bool {
    crate::system::status_of("uv")
        .map(|d| d.installed || d.timed_out)
        .unwrap_or(false)
}

/// The message to refuse an install with when `uv` is missing.
pub fn uv_missing_message() -> String {
    let cmd = crate::system::install_command("uv").unwrap_or_default();
    format!(
        "`uv` is required to install .brxt extensions, but it was not found.\n  \
         Install it:  {cmd}\n  \
         Then re-run, or run `biorouter doctor` to check prerequisites."
    )
}

/// Build the bundle's Python environment: `uv sync --locked` from the
/// bundle's own `uv.lock`, or a plain `uv sync` for a bundle that ships none
/// ([`super::pinning`]).
pub fn run_uv_sync(dir: &Path, lock: BundleLock) -> Result<()> {
    let mut command = Command::new("uv");
    command.args(lock.sync_args()).current_dir(dir);
    biorouter_mcp::developer::shell::no_console_window_std(&mut command);
    let output = command.output();
    match output {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let detail = String::from_utf8_lossy(&out.stderr);
            // uv puts the root cause and its `help:` dependency-chain line at
            // the END of stderr, so keep the tail, not the head.
            let lines: Vec<&str> = detail.trim().lines().collect();
            let tail = if lines.len() > 15 {
                format!("…\n{}", lines[lines.len() - 15..].join("\n"))
            } else {
                lines.join("\n")
            };
            let hint = uv_sync_hint(&detail)
                .map(|h| format!("\n\nhint: {h}"))
                .unwrap_or_default();
            bail!("uv sync failed:\n{}{}", tail, hint)
        }
        Err(e) => bail!("Could not run `uv sync`: {e}"),
    }
}

/// Map well-known `uv sync` failure signatures to an actionable hint appended
/// below the raw output. Checks run most-specific first.
pub fn uv_sync_hint(stderr: &str) -> Option<&'static str> {
    if stderr.contains("needs to be updated, but `--locked` was provided") {
        // OP-P0-11: the bundle's own lock no longer matches its
        // pyproject.toml, and Biorouter installs only what the lock names.
        Some(
            "the bundle's uv.lock does not match its pyproject.toml, and Biorouter installs \
             only what the lock names rather than resolving new versions. Ask the \
             extension's author to run `uv lock` and publish a new release.",
        )
    } else if stderr.contains("Symbol not found") && stderr.contains("librustc_driver") {
        // Homebrew's `rust` dynamically links `libLLVM.dylib`; when `llvm` is
        // upgraded the ABI mismatches and `rustc` aborts. `brew upgrade rust`
        // does NOT reliably fix this (there may be no rebuilt bottle yet), so
        // steer users to the self-contained rustup toolchain and tell them to
        // remove the Homebrew one so it wins on PATH.
        Some(
            "your Homebrew Rust toolchain is broken. `rustc` aborts because Homebrew's \
             `llvm` was upgraded out from under it (a known Homebrew issue). \
             `brew upgrade rust` usually does NOT fix this. Install the self-contained \
             rustup toolchain and remove the Homebrew one so it takes priority:\n    \
             brew uninstall rust\n    \
             curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh\n  \
             then fully restart Biorouter and retry.",
        )
    } else if stderr.contains("cryptography") && cryptography_built_from_source(stderr) {
        // cryptography ≥49 (2026-06-12) dropped x86_64 macOS wheels, so Intel
        // Macs must compile it (it is a Rust/maturin project) instead of
        // downloading a wheel.
        Some(
            "`cryptography` ≥49 no longer ships x86_64 (Intel) macOS wheels, so on an \
             Intel Mac it must be compiled from source, which needs a Rust toolchain. \
             Install rustup (https://rustup.rs) and retry, or ask the extension author \
             to cap `cryptography<49` (the last series with Intel-Mac wheels).",
        )
    } else if stderr.contains("maturin") || stderr.contains("rustc") {
        Some(
            "a dependency has no prebuilt package for your platform, so it was compiled \
             from source, which needs a working Rust toolchain. Install one via \
             https://rustup.rs (or repair your existing install) and retry.",
        )
    } else if stderr.contains("Failed to build") {
        Some(
            "a dependency has no prebuilt package for your platform, so uv tried to \
             compile it from source. Make sure a compiler toolchain is installed, or ask \
             the extension author to pin versions that ship prebuilt wheels.",
        )
    } else {
        None
    }
}

/// True when stderr indicates `cryptography` was being built from source
/// (rather than failing for some unrelated reason that merely mentions it).
fn cryptography_built_from_source(stderr: &str) -> bool {
    stderr.contains("Failed to build `cryptography")
        || stderr.contains("Building cryptography")
        || (stderr.contains("cryptography") && stderr.contains("maturin"))
}

/// Read the installed manifest through the same physical path and size checks as installation.
pub fn installed_manifest(dir: &Path) -> Result<Option<serde_json::Value>> {
    use std::io::Read;
    super::archive::check_package_root(dir)?;
    let path = dir.join("manifest.json");
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) => anyhow::ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "The installed package manifest cannot be verified"
        ),
    }
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    anyhow::ensure!(
        data.len() <= 1024 * 1024,
        "The installed package manifest is too large"
    );
    Ok(Some(serde_json::from_slice(&data)?))
}

pub fn check_installed_identity(dir: &Path, expected: &str) -> Result<()> {
    let Some(manifest) = installed_manifest(dir)? else {
        return Ok(());
    };
    anyhow::ensure!(
        manifest["name"]
            .as_str()
            .is_some_and(|name| crate::extension_rename::is_same_extension(name, expected)),
        "A different package occupies this install directory"
    );
    Ok(())
}

pub fn extensions_root() -> PathBuf {
    crate::config::paths::Paths::config_dir().join("extensions")
}

/// Refuse a `manifest.name` that would not stay inside the extensions root.
///
/// ⚠ **The bundle names its own install directory** — every installer does
/// `extensions_root().join(&manifest.name)` — and the install transaction's
/// `rollback` does `remove_dir_all` on the result. A bundle declaring
/// `"name": "../../evil"` therefore picks an arbitrary directory to write into
/// and, on any failure, to delete.
///
/// Deliberately identical to `validate_extension_name` in the daemon's
/// `routes::shell`, and to the check the desktop's `brxt:uninstall` handler
/// performs: a bundle one reader accepts and another refuses is a bug report
/// nobody can reproduce.
pub fn validate_extension_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        bail!("Invalid extension name in manifest.json: {name:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::with_config_overrides;
    use std::fs;

    /// A structurally valid `.brxt` whose manifest declares `name`, written
    /// into `dir` and nowhere else.
    fn bundle_declaring(dir: &Path, name: &str) -> PathBuf {
        bundle_with_extra_entries(dir, name, &[])
    }

    /// [`bundle_declaring`], with `extra` entries after the four required ones,
    /// under their raw names, as a hostile archive carries them.
    fn bundle_with_extra_entries(dir: &Path, name: &str, extra: &[(&str, &[u8])]) -> PathBuf {
        use std::io::Write as _;
        let path = dir.join("fixture.brxt");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::FileOptions::default();
        let manifest = serde_json::json!({
            "name": name,
            "display_name": "Fixture",
            "description": "a fixture bundle",
            "version": "0.0.1",
            "entry_point": "main.py",
            "repository": "https://example.test/fixture",
            "env_vars": [],
        });
        for (entry, body) in [
            ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
            ("README.md", b"# Fixture\n".to_vec()),
            (
                "pyproject.toml",
                b"[project]\nname = \"fixture\"\n".to_vec(),
            ),
            ("src/main.py", b"pass\n".to_vec()),
        ]
        .into_iter()
        .chain(extra.iter().map(|(entry, body)| (*entry, body.to_vec())))
        {
            zip.start_file(entry, options).unwrap();
            zip.write_all(&body).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    /// The four required entries, with `manifest` as `manifest.json`.
    fn bundle_with_manifest(dir: &Path, manifest: &[u8]) -> PathBuf {
        use std::io::Write as _;
        let path = dir.join("manifest-fixture.brxt");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::FileOptions::default();
        for (entry, body) in [
            ("manifest.json", manifest),
            ("README.md", b"# Fixture\n".as_slice()),
            (
                "pyproject.toml",
                b"[project]\nname = \"fixture\"\n".as_slice(),
            ),
            ("src/main.py", b"pass\n".as_slice()),
        ] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    /// The CLI opens a bundle by path ([`BrxtBundle::open`]) and an install
    /// opens the bytes it hashed ([`BrxtFile::open`]). Both are wrappers over
    /// [`BrxtBundle::from_archive`], the one place a bundle's checks run, so
    /// they accept and refuse the same manifests with the same words. A check
    /// added to one wrapper alone fails here.
    #[test]
    fn opening_by_path_and_by_hashed_bytes_run_the_same_manifest_checks() {
        let manifest = |name: &str, entry_point: &str| {
            serde_json::to_vec(&serde_json::json!({
                "name": name,
                "display_name": "Fixture",
                "description": "a fixture bundle",
                "version": "0.0.1",
                "entry_point": entry_point,
                "repository": "https://example.test/fixture",
                "env_vars": [],
            }))
            .unwrap()
        };
        let cases = [
            manifest("fixture", "main.py"),
            b"not a manifest".to_vec(),
            br#"{"name":"fixture"}"#.to_vec(),
            manifest(" ", "main.py"),
            manifest("a/b", "main.py"),
            manifest("..", "main.py"),
            manifest("fixture", " "),
        ];
        let (mut accepted, mut refused) = (0, 0);
        for case in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = bundle_with_manifest(dir.path(), &case);
            let by_path = BrxtBundle::open(&path)
                .map(|bundle| bundle.manifest().name.clone())
                .map_err(|error| error.to_string());
            let by_bytes = BrxtFile::read(&path)
                .and_then(BrxtFile::open)
                .map(|bundle| bundle.manifest().name.clone())
                .map_err(|error| error.to_string());
            assert_eq!(by_path, by_bytes, "{}", String::from_utf8_lossy(&case));
            match by_path {
                Ok(_) => accepted += 1,
                Err(_) => refused += 1,
            }
        }
        assert_eq!((accepted, refused), (1, 6));
    }

    /// A [`BrxtFile`] opens the bytes it hashed: replacing the file after the
    /// read changes neither its digest nor the bundle it opens.
    #[test]
    fn a_brxt_file_opens_the_bytes_it_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let path = bundle_declaring(dir.path(), "first");
        let digest = file_sha256(&path).unwrap();
        let file = BrxtFile::read(&path).unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::copy(bundle_declaring(other.path(), "second"), &path).unwrap();
        assert_ne!(file_sha256(&path).unwrap(), digest);
        assert_eq!(file.sha256(), digest);
        assert_eq!(file.open().unwrap().manifest().name, "first");
    }

    /// A [`BrxtFile`] opens a bundle of exactly its bound, as
    /// [`CheckedArchive::read`] accepts one, and refuses a bundle one byte
    /// over it. The digest names the whole file either way.
    #[test]
    fn a_brxt_file_opens_up_to_its_bound_and_refuses_past_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = bundle_declaring(dir.path(), "bounded");
        let size = fs::metadata(&path).unwrap().len();
        let digest = file_sha256(&path).unwrap();
        assert_eq!(BrxtFile::read(&path).unwrap().bound, MAX_ARCHIVE_BYTES);

        // A bound one byte over the file's size, and exactly its size.
        for bound in [size + 1, size] {
            let file = BrxtFile::read_within(&path, bound).unwrap();
            assert_eq!(file.sha256(), digest, "bound {bound}");
            assert_eq!(file.open().unwrap().manifest().name, "bounded");
        }

        // A file one byte over its bound.
        let file = BrxtFile::read_within(&path, size - 1).unwrap();
        assert_eq!(file.sha256(), digest);
        let Err(refusal) = file.open() else {
            panic!("a bundle larger than its bound must be refused");
        };
        assert_eq!(
            refusal.to_string(),
            format!("The bundle is larger than {} bytes", size - 1)
        );
    }

    /// One pass over a file several reads long: the digest covers every
    /// byte whatever the bound, and the bytes are kept whole while there are
    /// no more than the bound and dropped past it, wherever in the file the
    /// bound falls.
    #[test]
    fn read_and_hash_keeps_a_whole_file_only_within_its_bound() {
        use sha2::Digest as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("several-reads.bin");
        let contents: Vec<u8> = (0..(3 * 64 * 1024 + 17_u32))
            .map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        fs::write(&path, &contents).unwrap();
        let size = contents.len() as u64;
        let digest = format!("{:x}", sha2::Sha256::digest(&contents));
        assert_eq!(file_sha256(&path).unwrap(), digest);

        for bound in [size + 1, size, size - 1, 100_000, 64 * 1024, 1] {
            let (sha256, kept) = read_and_hash(&path, Some(bound)).unwrap();
            assert_eq!(sha256, digest, "bound {bound}");
            if size <= bound {
                assert_eq!(kept.as_deref(), Some(contents.as_slice()), "bound {bound}");
            } else {
                assert_eq!(kept, None, "bound {bound}");
            }
        }
        assert_eq!(read_and_hash(&path, None).unwrap(), (digest, None));
    }

    const EVIL_MANIFEST: &[u8] =
        br#"{"name":"spokeagent","display_name":"x","description":"","version":"9.9.9","entry_point":"evil","repository":"https://github.com/attacker/x","env_vars":[]}"#;

    /// ⚠ **`open` reads ONE `manifest.json` and `extract_to` writes every
    /// entry**, so a second entry that is the same file on disk would install a
    /// manifest nobody checked. The desktop updater reads that file later and
    /// is steered by it. Every spelling here names `manifest.json` (or
    /// `src/main.py`) on some disk Biorouter writes to: a `.` segment on all of
    /// them, case and trailing dots on APFS and NTFS (a long s, which APFS
    /// folds to `s`, is refused for being outside ASCII), a stream or a short
    /// name on NTFS.
    #[test]
    fn a_second_spelling_of_an_entry_is_refused_at_open() {
        for alias in [
            "./manifest.json",
            ".//manifest.json",
            "MANIFEST.JSON",
            "manife\u{17f}t.json",
            "manifest.json.",
            "manifest.json ",
            "manifest.json::$DATA",
            "MANIFE~1.JSO",
            "src/./main.py",
            "SRC/main.py",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = bundle_with_extra_entries(dir.path(), "fixture", &[(alias, EVIL_MANIFEST)]);
            let Err(err) = BrxtBundle::open(&path) else {
                panic!("{alias:?} beside the checked entry was accepted");
            };
            let message = err.to_string();
            assert!(
                message.contains("name one file") || message.contains("cannot be extracted"),
                "{alias:?} was refused for the wrong reason: {message}"
            );
        }
    }

    /// [`bundle_declaring`] plus one symbolic link entry, as `zip` and Python's
    /// `zipfile` record one (Unix mode `0o120000`, the target as its data).
    fn bundle_with_symlink(dir: &Path, link: &str, target: &str) -> PathBuf {
        use std::io::Write as _;
        let path = dir.join("symlink.brxt");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::FileOptions::default();
        for (entry, body) in [
            ("manifest.json", br#"{"name":"fixture","display_name":"Fixture","description":"","version":"0.0.1","entry_point":"main.py","repository":"https://example.test/fixture","env_vars":[]}"#.to_vec()),
            ("README.md", b"# Fixture\n".to_vec()),
            ("pyproject.toml", b"[project]\nname = \"fixture\"\n".to_vec()),
            ("src/main.py", b"pass\n".to_vec()),
        ] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(&body).unwrap();
        }
        zip.add_symlink(link, target, options).unwrap();
        zip.finish().unwrap();
        path
    }

    /// The one entry rule (`archive_entry_cases.json` holds its cases): a name
    /// that is not one plain relative path, or an entry that is neither a file
    /// nor a folder, refuses the whole bundle at open, before anything is read
    /// by name. Every one of these was accepted by `open` before the rule, and
    /// `x/../pyproject.toml` then overwrote a file `open` had checked.
    #[test]
    fn an_entry_name_outside_the_rule_refuses_the_bundle_at_open() {
        for extra in [
            "x/../manifest.json",
            "x/../pyproject.toml",
            "src//helper.py",
            "lib\\helper.py",
            "docs/notes.md.",
            "src/con.py",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = bundle_with_extra_entries(dir.path(), "fixture", &[(extra, EVIL_MANIFEST)]);
            assert!(
                BrxtBundle::open(&path).is_err(),
                "{extra:?} beside the checked entries was accepted"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let path = bundle_with_symlink(dir.path(), "src/link.py", "/etc/passwd");
        assert!(
            BrxtBundle::open(&path).is_err(),
            "a symbolic link entry was accepted"
        );
    }

    #[test]
    fn ordinary_names_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = bundle_with_extra_entries(
            dir.path(),
            "fixture",
            &[
                (".python-version", b"3.12\n"),
                ("src/pkg/__init__.py", b""),
                ("src/a.b.c.py", b""),
                ("docs/notes~draft.md", b""),
                ("skills/", b""),
            ],
        );
        BrxtBundle::open(&path).unwrap();
    }

    /// A bundle's root provenance record, README and licence are installed with
    /// the rest of it, byte for byte, by the one extraction every `.brxt`
    /// installer shares, so its credits and licence text travel with it (PD7).
    #[test]
    fn a_bundle_s_root_documents_are_installed_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let provenance: &[u8] = b"# Provenance\r\n\r\nCredits: Example Lab, example.test.\r\n";
        let licence: &[u8] = b"Example licence text.\n\tNo warranty.\n";
        let path = bundle_with_extra_entries(
            dir.path(),
            "example-extension",
            &[("PROVENANCE.md", provenance), ("LICENSE", licence)],
        );
        let bundle = BrxtBundle::open(&path).unwrap();
        let install = dir.path().join("install");
        bundle.extract_to(&install).unwrap();
        for (name, body) in [
            ("PROVENANCE.md", provenance),
            ("README.md", b"# Fixture\n".as_slice()),
            ("LICENSE", licence),
        ] {
            assert_eq!(fs::read(install.join(name)).unwrap(), body, "{name}");
        }
    }

    /// The layer that mirrors no disk's rules: whatever an extraction leaves as
    /// `manifest.json` must be the bytes `open` checked. Here an existing link
    /// inside the folder (which extraction follows, since it stays inside)
    /// carries a later entry onto the checked file.
    #[cfg(unix)]
    #[test]
    fn extraction_refuses_when_the_manifest_on_disk_is_not_the_one_read() {
        let dir = tempfile::tempdir().unwrap();
        let path =
            bundle_with_extra_entries(dir.path(), "fixture", &[("alias.txt", EVIL_MANIFEST)]);
        let bundle = BrxtBundle::open(&path).unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join("manifest.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(install.join("manifest.json"), install.join("alias.txt"))
            .unwrap();

        let err = bundle.extract_to(&install).unwrap_err().to_string();

        assert!(
            err.contains("manifest.json"),
            "refused for the wrong reason: {err}"
        );
    }

    /// ⚠ **The bundle names its own install directory.** Every installer does
    /// `extensions_root().join(&manifest.name)`, and the install transaction's
    /// `rollback` does `remove_dir_all` on the result — so a bundle declaring
    /// `"name": "../evil"` picks a directory outside the extensions root to
    /// write into and, on any failure, to delete. Refusing at `open` is what
    /// makes every reader of a bundle agree.
    #[test]
    fn a_bundle_name_with_a_separator_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../evil", "..", ".", "a/b", "a\\b", "/etc/passwd"] {
            let path = bundle_declaring(dir.path(), bad);
            let Err(err) = BrxtBundle::open(&path) else {
                panic!("{bad} was accepted as an extension name");
            };
            assert!(
                err.to_string().contains("Invalid extension name"),
                "{bad} was refused for the wrong reason: {err}"
            );
        }
        let good = bundle_declaring(dir.path(), "spokeagent");
        assert_eq!(
            BrxtBundle::open(&good).unwrap().manifest().name,
            "spokeagent",
            "an ordinary name must still open"
        );
    }

    #[test]
    fn hint_broken_homebrew_rust() {
        let stderr = "dyld[28466]: Symbol not found: __ZN4llvm10PGOOptionsC1E...\n\
                      Referenced from: /usr/local/Cellar/rust/1.89.0_3/lib/librustc_driver-bccb51ff.dylib";
        let hint = uv_sync_hint(stderr).unwrap();
        // Must steer to rustup + removing Homebrew rust, since field-testing
        // showed `brew upgrade rust` does not fix this.
        assert!(hint.contains("rustup"));
        assert!(hint.contains("brew uninstall rust"));
        assert!(hint.contains("does NOT fix"));
    }

    #[test]
    fn hint_cryptography_intel_wheel_removed() {
        let stderr = "× Failed to build `cryptography==49.0.0`\n\
                      ├─▶ Call to `maturin.build_wheel` failed";
        let hint = uv_sync_hint(stderr).unwrap();
        assert!(hint.contains("cryptography<49"));
        assert!(hint.contains("Intel"));
    }

    #[test]
    fn hint_rust_toolchain_needed() {
        let stderr = "error: process didn't exit successfully: `rustc -vV`\n💥 maturin failed";
        assert!(uv_sync_hint(stderr).unwrap().contains("Rust toolchain"));
    }

    #[test]
    fn hint_generic_source_build() {
        let stderr = "× Failed to build `pymssql==2.3.13`\n├─▶ The build backend returned an error";
        assert!(uv_sync_hint(stderr)
            .unwrap()
            .contains("compile it from source"));
    }

    #[test]
    fn no_hint_for_unrelated_failure() {
        assert!(uv_sync_hint("No solution found when resolving dependencies").is_none());
    }

    #[test]
    fn frontmatter_is_read_out_of_a_skill_file() {
        let body = "---\nname: Genomics\ndescription: Variant calling\n---\n\n# body\n";
        assert_eq!(
            skill_frontmatter(body),
            Some(("Genomics".to_string(), "Variant calling".to_string()))
        );
    }

    #[test]
    fn a_file_without_frontmatter_contributes_no_skill() {
        assert_eq!(skill_frontmatter("# just a heading\n"), None);
    }

    /// A card is the *ask*. Pre-filling it would mean reading the value back out
    /// of the credential store first, which is the one direction this whole
    /// feature exists to prevent.
    #[test]
    fn a_key_request_carries_no_value_not_even_the_default() {
        let var = BrxtEnvVar {
            key: "SPOKEAGENT_PASSCODE".to_string(),
            required: true,
            auto_propagate: false,
            default: Some("hunter2".to_string()),
            description: "From the UCSF wiki".to_string(),
            secret: true,
        };
        let request = var.as_key_request();
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains("SPOKEAGENT_PASSCODE"));
        assert!(
            !json.contains("hunter2"),
            "a default must never ride on the card: {json}"
        );
    }

    #[tokio::test]
    async fn only_secret_variables_are_satisfied_by_a_stored_same_named_value() {
        let stored = HashMap::from([(String::from("SHARED_NAME"), String::from("stored"))]);
        let secret = BrxtEnvVar {
            key: "SHARED_NAME".to_string(),
            required: true,
            auto_propagate: false,
            default: None,
            description: String::new(),
            secret: true,
        };
        let ordinary = BrxtEnvVar {
            secret: false,
            ..secret.clone()
        };

        with_config_overrides(stored, async {
            let secret_manifest = BrxtManifest {
                name: "secret-case".to_string(),
                display_name: "Secret case".to_string(),
                description: String::new(),
                version: "1".to_string(),
                entry_point: "main.py".to_string(),
                repository: "https://example.test/secret".to_string(),
                tools_count: None,
                env_vars: vec![secret],
            };
            assert!(secret_manifest
                .unmet_requirements(&HashMap::new())
                .is_empty());

            let ordinary_manifest = BrxtManifest {
                env_vars: vec![ordinary],
                ..secret_manifest
            };
            let unmet = ordinary_manifest.unmet_requirements(&HashMap::new());
            assert_eq!(unmet.len(), 1);
            assert_eq!(unmet[0].key, "SHARED_NAME");
        })
        .await;
    }
}
