//! Supporting files the built-in skills ship beside their `SKILL.md` (J-P01).
//!
//! Each file reaches the model two ways:
//!
//! 1. **As text inside the skill.** [`append_text`] adds every shipped file to
//!    the body of the exact shipped copy, so a workflow, a Windows install and
//!    a chat whose disk copy is refused all still get the words.
//! 2. **As a read-only file on disk**, for tools that want a path. On Unix,
//!    [`materialise`] writes the files into a private generation under
//!    `<skills>/.biorouter-assets/`, and [`AssetStore`] hands out their paths
//!    only after checking every byte against a SHA-256 pinned in this file.
//!
//! The disk copy is guarded the way a file a model may be told to read has to
//! be:
//!
//! - **Handles, not paths.** The skills folder, the asset folder, the current
//!   generation and every folder inside it are opened once with `O_NOFOLLOW`,
//!   and every later step works relative to those handles. Nothing is
//!   re-resolved by name between the check and the write.
//! - **Identity recorded at creation.** Each file's device and inode go into
//!   the generation's manifest when it is written and are compared at load, so
//!   a file swapped for another with the same bytes is still noticed.
//! - **Repair only what Biorouter made.** A folder without the ownership
//!   marker is somebody else's: it is refused and never written to. The one
//!   exception is an empty one, which is what a start that stopped between
//!   creating the folder and writing its marker leaves; it is claimed.
//! - **Never replace in place.** A repair writes a whole new generation and
//!   switches the `current` pointer with one rename, so a read-only or
//!   half-written old copy is never patched.
//! - **The use re-checks the check.** [`AssetStore::files`] compares the path
//!   it is about to hand out with the identities it verified, and refuses when
//!   the skills folder, the asset folder or a file was swapped since.
//!
//! Windows keeps only the text: `MoveFileExW` cannot replace a read-only
//! target, and clearing the attribute would mean trusting a path between the
//! check and the use. See `docs/extensions/skill-catalog.md`.

use std::fmt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{shipped_skills, skills_root, Skill};
use crate::config::paths::Paths;

/// The folder under the skills root that holds the shipped files.
pub const ASSET_DIR: &str = ".biorouter-assets";

/// Present only in an asset folder Biorouter created. Without it nothing in
/// the folder is repaired or removed.
pub const OWNERSHIP_MARKER: &str = ".biorouter-asset-root-v1";

/// The heading [`append_text`] writes. Its presence in a skill's body says the
/// shipped copy was recognised, which is what makes the disk copy relevant.
const SHIPPED_TEXT_HEADING: &str = "\n\n## Shipped supporting files";

struct Asset {
    name: &'static str,
    text: &'static str,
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
    assets: &[
        Asset {
            name: "references/supporting-files.md",
            text: include_str!(
                "builtin_skills/develop-biorouter-skill/references/supporting-files.md"
            ),
            sha256: "54d4ece54810fa7571ffa0c69be9aa5c1e1a08dcff2f49e4246c14fb3ee0b8eb",
        },
        Asset {
            name: "references/optimizing-the-description.md",
            text: include_str!(
                "builtin_skills/develop-biorouter-skill/references/optimizing-the-description.md"
            ),
            sha256: "1052f08e14b23f4f0c52f8374a921537e6bd135db0c4379bfd57cd3ae34b52b2",
        },
    ],
}];

/// Every shipped file, as `(skill, path relative to the skill)`.
pub fn shipped_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    SHIPPED.iter().flat_map(|entry| {
        entry
            .assets
            .iter()
            .map(move |asset| (entry.name, asset.name))
    })
}

fn shipped_asset(skill: &str, relative: &str) -> Option<&'static Asset> {
    SHIPPED
        .iter()
        .filter(|entry| entry.name == skill)
        .flat_map(|entry| entry.assets.iter())
        .find(|asset| asset.name == relative)
}

/// The bytes Biorouter ships for one file.
pub fn shipped_bytes(skill: &str, relative: &str) -> Option<&'static [u8]> {
    shipped_asset(skill, relative).map(|asset| asset.text.as_bytes())
}

/// The SHA-256, in lowercase hex, every copy of one file must match.
pub fn pinned_sha256(skill: &str, relative: &str) -> Option<&'static str> {
    shipped_asset(skill, relative).map(|asset| asset.sha256)
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Where the shipped files of a skills root live.
pub fn asset_dir(skills_root: &Path) -> PathBuf {
    skills_root.join(ASSET_DIR)
}

/// One verified shipped file, ready to name to a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShippedFile {
    pub skill: &'static str,
    pub relative: &'static str,
    pub path: PathBuf,
}

/// Why the disk copy was not offered or not written. Every message is a plain
/// sentence a person can act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetRefusal {
    /// This platform keeps the shipped files as text inside the skill.
    Unsupported(String),
    /// Nothing has been written yet.
    Missing(String),
    /// A folder Biorouter did not create sits where the files go.
    NotOurs(String),
    /// A shipped file was changed, removed or replaced.
    Tampered(String),
    /// A link, a folder other accounts can change, or a swap between the check
    /// and the use. Never followed, never repaired.
    Unsafe(String),
    /// The folder cannot be written, so a repair could not be made.
    ReadOnly(String),
    /// Anything else the filesystem refused.
    Io(String),
}

impl AssetRefusal {
    pub fn message(&self) -> &str {
        match self {
            Self::Unsupported(message)
            | Self::Missing(message)
            | Self::NotOurs(message)
            | Self::Tampered(message)
            | Self::Unsafe(message)
            | Self::ReadOnly(message)
            | Self::Io(message) => message,
        }
    }
}

impl fmt::Display for AssetRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for AssetRefusal {}

#[cfg(not(unix))]
const UNSUPPORTED: &str = "On this platform Biorouter delivers a built-in skill's supporting \
                           files as text inside the skill, not as files on disk.";

fn for_skill(skill: &Skill, source: &str) -> Option<&'static SkillAssets> {
    let root = skills_root(&Paths::config_dir());
    if skill.source_root != root {
        return None;
    }

    SHIPPED.iter().find(|entry| {
        let parent = entry
            .bundle
            .map_or_else(|| root.clone(), |bundle| root.join(bundle));
        entry.name == skill.metadata.name
            && entry.bundle == skill.bundle_name.as_deref()
            && parent.join(entry.name) == skill.directory
            && shipped_skills().any(|(name, text)| *name == entry.name && *text == source)
    })
}

pub(super) fn append_text(skill: &mut Skill, source: &str) {
    if let Some(entry) = for_skill(skill, source) {
        skill.body.push_str(SHIPPED_TEXT_HEADING);
        for asset in entry.assets {
            skill.body.push_str("\n\n### ");
            skill.body.push_str(asset.name);
            skill.body.push_str("\n\n");
            skill.body.push_str(asset.text);
        }
    }
}

/// The section a skill load adds about the disk copy: the verified paths, or
/// the sentence saying why none is offered. `None` for a skill that ships no
/// files, for a copy that is not the shipped one, and where there is nothing
/// on disk to talk about.
pub(super) fn on_disk_section(skill: &Skill) -> Option<String> {
    let root = skills_root(&Paths::config_dir());
    if skill.source_root != root || !skill.body.contains(SHIPPED_TEXT_HEADING) {
        return None;
    }
    let entry = SHIPPED.iter().find(|entry| {
        let parent = entry
            .bundle
            .map_or_else(|| root.clone(), |bundle| root.join(bundle));
        entry.name == skill.metadata.name
            && entry.bundle == skill.bundle_name.as_deref()
            && parent.join(entry.name) == skill.directory
    })?;

    let mut section = String::from("## Shipped supporting files on disk\n\n");
    match AssetStore::open(&root).and_then(|store| store.files()) {
        Ok(files) => {
            let mine: Vec<ShippedFile> = files
                .into_iter()
                .filter(|file| file.skill == entry.name)
                .collect();
            if mine.is_empty() {
                return None;
            }
            section.push_str(
                "Read-only copies of the files above, each checked against the version \
                 Biorouter ships:\n",
            );
            for file in mine {
                section.push_str(&format!("- {}: {}\n", file.relative, file.path.display()));
            }
        }
        Err(AssetRefusal::Unsupported(_)) | Err(AssetRefusal::Missing(_)) => return None,
        Err(refusal) => {
            section.push_str(refusal.message());
            section.push_str(
                " No path is offered. The text under \"Shipped supporting files\" above is the \
                 version Biorouter ships.\n",
            );
        }
    }
    Some(section)
}

/// Write the shipped files under `skills_root`, or repair them, and return
/// the verified copies.
///
/// A copy that already verifies is left alone. A changed, missing or partly
/// written copy is replaced by a new generation, but only inside a folder that
/// carries [`OWNERSHIP_MARKER`]. An empty folder without the marker is
/// claimed first. A link, a folder other accounts can change, or a folder
/// without the marker that holds anything is refused and never written to.
pub fn materialise(skills_root: &Path) -> Result<Vec<ShippedFile>, AssetRefusal> {
    match AssetStore::open(skills_root) {
        Ok(store) => return store.files(),
        // A folder without the marker is claimed only when it is empty; the
        // writer judges that and refuses any other.
        Err(AssetRefusal::Missing(_))
        | Err(AssetRefusal::Tampered(_))
        | Err(AssetRefusal::NotOurs(_)) => {}
        Err(other) => return Err(other),
    }
    imp::write_generation(skills_root)?;
    AssetStore::open(skills_root)?.files()
}

/// The shipped files under one skills root, verified and held open.
///
/// [`AssetStore::open`] is the check: it reads every file through handles and
/// compares it with the pin and with the identity recorded when it was
/// written. [`AssetStore::files`] is the use: it hands out paths only while
/// those paths still lead to what was checked.
pub struct AssetStore {
    inner: imp::Held,
}

impl AssetStore {
    /// Verify the shipped files under `skills_root`. Never writes.
    pub fn open(skills_root: &Path) -> Result<Self, AssetRefusal> {
        imp::open_held(skills_root).map(|inner| Self { inner })
    }

    /// The verified files, after re-checking that each path still names the
    /// folder or file that was verified.
    pub fn files(&self) -> Result<Vec<ShippedFile>, AssetRefusal> {
        imp::files(&self.inner)
    }
}

#[cfg(not(unix))]
mod imp {
    use super::{AssetRefusal, ShippedFile, UNSUPPORTED};
    use std::path::Path;

    pub(super) struct Held;

    pub(super) fn open_held(_skills_root: &Path) -> Result<Held, AssetRefusal> {
        Err(AssetRefusal::Unsupported(UNSUPPORTED.to_string()))
    }

    pub(super) fn files(_held: &Held) -> Result<Vec<ShippedFile>, AssetRefusal> {
        Err(AssetRefusal::Unsupported(UNSUPPORTED.to_string()))
    }

    pub(super) fn write_generation(_skills_root: &Path) -> Result<(), AssetRefusal> {
        Err(AssetRefusal::Unsupported(UNSUPPORTED.to_string()))
    }
}

#[cfg(unix)]
mod imp {
    use std::collections::HashMap;
    use std::io::{self, Read, Write};
    use std::os::fd::OwnedFd;
    use std::path::{Path, PathBuf};

    use super::sys::{self, Identity, Stat};
    use super::{
        asset_dir, sha256_hex, AssetRefusal, ShippedFile, ASSET_DIR, OWNERSHIP_MARKER, SHIPPED,
    };

    const CURRENT: &str = "current";
    const MANIFEST: &str = "manifest";
    const MANIFEST_HEADER: &str = "biorouter-shipped-assets v1";
    const MARKER_TEXT: &str = "Created by Biorouter. Holds read-only copies of the files the \
                               built-in skills ship. Biorouter rewrites it as needed.\n";
    /// Generations kept before a repair is refused rather than adding another.
    const MAX_GENERATIONS: usize = 8;
    /// Larger than any shipped file; a bigger file is not read whole.
    const MAX_FILE_BYTES: u64 = 4 << 20;
    const MAX_SMALL_FILE_BYTES: u64 = 64 << 10;

    struct HeldFile {
        skill: &'static str,
        relative: &'static str,
        identity: Identity,
    }

    pub(super) struct Held {
        root_path: PathBuf,
        root_id: Identity,
        assets_id: Identity,
        generation_name: String,
        generation_id: Identity,
        files: Vec<HeldFile>,
        // Kept open so the identities above stay pinned to live objects for
        // as long as the store is.
        _root: OwnedFd,
        _assets: OwnedFd,
        _generation: OwnedFd,
    }

    fn sentence_for(error: &io::Error) -> String {
        match error.raw_os_error() {
            Some(code) if code == libc::EACCES || code == libc::EPERM => {
                "permission was denied".to_string()
            }
            Some(code) if code == libc::EROFS => "the disk is read-only".to_string(),
            Some(code) if code == libc::ENOSPC => "the disk is full".to_string(),
            _ => match error.kind() {
                io::ErrorKind::NotFound => "it does not exist".to_string(),
                _ => "the system refused it".to_string(),
            },
        }
    }

    fn is_link_error(error: &io::Error) -> bool {
        matches!(error.raw_os_error(), Some(code) if code == libc::ELOOP || code == libc::ENOTDIR)
    }

    fn is_read_only_error(error: &io::Error) -> bool {
        matches!(
            error.raw_os_error(),
            Some(code) if code == libc::EACCES || code == libc::EPERM || code == libc::EROFS
        )
    }

    fn open_root(skills_root: &Path) -> Result<(OwnedFd, Stat), AssetRefusal> {
        let root = sys::open_dir_path(skills_root).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                AssetRefusal::Missing(format!(
                    "The skills folder {} does not exist yet, so no shipped files are on disk.",
                    skills_root.display()
                ))
            } else if is_link_error(&error) {
                AssetRefusal::Unsafe(format!(
                    "{} is a link or not a folder, so Biorouter does not read or write shipped \
                     files through it.",
                    skills_root.display()
                ))
            } else {
                AssetRefusal::Io(format!(
                    "Biorouter could not open the skills folder {} ({}).",
                    skills_root.display(),
                    sentence_for(&error)
                ))
            }
        })?;
        let stat = sys::fstat(&root).map_err(|error| io_refusal(skills_root, &error))?;
        Ok((root, stat))
    }

    fn io_refusal(path: &Path, error: &io::Error) -> AssetRefusal {
        AssetRefusal::Io(format!(
            "Biorouter could not read {} ({}).",
            path.display(),
            sentence_for(error)
        ))
    }

    /// A folder Biorouter keeps its shipped files in must belong to this
    /// account and be closed to every other one.
    fn require_private(stat: &Stat, path: &Path) -> Result<(), AssetRefusal> {
        if !sys::is_dir(stat.mode) {
            return Err(AssetRefusal::Unsafe(format!(
                "{} is not a folder, so Biorouter does not use it for shipped files.",
                path.display()
            )));
        }
        if stat.uid != sys::effective_uid() || stat.mode & 0o022 != 0 {
            return Err(AssetRefusal::Unsafe(format!(
                "{} can be changed by another account, so Biorouter does not trust the files in \
                 it.",
                path.display()
            )));
        }
        Ok(())
    }

    fn open_assets(root: &OwnedFd, skills_root: &Path) -> Result<(OwnedFd, Stat), AssetRefusal> {
        let path = asset_dir(skills_root);
        let assets = sys::open_dir_at(root, ASSET_DIR).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                AssetRefusal::Missing(format!(
                    "Biorouter has not written its shipped files to {} yet.",
                    path.display()
                ))
            } else if is_link_error(&error) {
                AssetRefusal::Unsafe(format!(
                    "{} is a link or not a folder, so Biorouter does not read or write shipped \
                     files through it.",
                    path.display()
                ))
            } else {
                io_refusal(&path, &error)
            }
        })?;
        let stat = sys::fstat(&assets).map_err(|error| io_refusal(&path, &error))?;
        require_private(&stat, &path)?;
        Ok((assets, stat))
    }

    fn require_marker(assets: &OwnedFd, path: &Path) -> Result<(), AssetRefusal> {
        let not_ours = || {
            AssetRefusal::NotOurs(format!(
                "Biorouter did not create {}, so it leaves that folder alone and delivers the \
                 shipped files as text inside the skill.",
                path.display()
            ))
        };
        match sys::stat_at_nofollow(assets, OWNERSHIP_MARKER) {
            Ok(stat) if sys::is_file(stat.mode) => Ok(()),
            Ok(_) => Err(not_ours()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(not_ours()),
            Err(error) => Err(io_refusal(path, &error)),
        }
    }

    fn is_generation_name(name: &str) -> bool {
        name.strip_prefix("g-").is_some_and(|hex| {
            !hex.is_empty() && hex.len() <= 48 && hex.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }

    fn tampered(path: &Path, why: &str) -> AssetRefusal {
        AssetRefusal::Tampered(format!(
            "The shipped copy at {} {why}, so Biorouter does not offer it. Biorouter writes a \
             fresh copy the next time it starts.",
            path.display()
        ))
    }

    /// Read a small regular file through a handle, refusing a link.
    fn read_small(dir: &OwnedFd, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        let file = sys::open_file_at(dir, name)?;
        let stat = sys::fstat(&file)?;
        if !sys::is_file(stat.mode) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a file"));
        }
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
        }
        Ok(bytes)
    }

    /// `<skill>/<relative>` split into folders and a file name, each checked
    /// to be one plain component.
    fn components(
        skill: &'static str,
        relative: &'static str,
    ) -> (Vec<&'static str>, &'static str) {
        let mut parts: Vec<&'static str> =
            std::iter::once(skill).chain(relative.split('/')).collect();
        let leaf = parts.pop().unwrap_or(skill);
        debug_assert!(parts
            .iter()
            .chain(std::iter::once(&leaf))
            .all(|part| !part.is_empty() && *part != "." && *part != ".."));
        (parts, leaf)
    }

    fn manifest_key(skill: &str, relative: &str) -> String {
        format!("{skill}/{relative}")
    }

    fn parse_manifest(text: &str) -> Option<HashMap<String, (String, Identity)>> {
        let mut lines = text.lines();
        if lines.next()? != MANIFEST_HEADER {
            return None;
        }
        let mut entries = HashMap::new();
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split(' ');
            let sha = fields.next()?.to_string();
            let dev = fields.next()?.parse().ok()?;
            let ino = fields.next()?.parse().ok()?;
            let key = fields.next()?.to_string();
            if fields.next().is_some() {
                return None;
            }
            entries.insert(key, (sha, Identity { dev, ino }));
        }
        Some(entries)
    }

    pub(super) fn open_held(skills_root: &Path) -> Result<Held, AssetRefusal> {
        let (root, root_stat) = open_root(skills_root)?;
        let assets_path = asset_dir(skills_root);
        let (assets, assets_stat) = open_assets(&root, skills_root)?;
        require_marker(&assets, &assets_path)?;

        let pointer = match read_small(&assets, CURRENT, 256) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(tampered(&assets_path.join(CURRENT), "is missing"));
            }
            Err(_) => {
                return Err(tampered(
                    &assets_path.join(CURRENT),
                    "is not a plain file Biorouter wrote",
                ));
            }
        };
        let generation_name = String::from_utf8(pointer)
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|name| is_generation_name(name))
            .ok_or_else(|| {
                tampered(
                    &assets_path.join(CURRENT),
                    "does not name a copy Biorouter wrote",
                )
            })?;
        let generation_path = assets_path.join(&generation_name);
        let generation = sys::open_dir_at(&assets, &generation_name).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                tampered(&generation_path, "is missing")
            } else {
                tampered(&generation_path, "is a link or not a folder")
            }
        })?;
        let generation_stat =
            sys::fstat(&generation).map_err(|error| io_refusal(&generation_path, &error))?;
        require_private(&generation_stat, &generation_path)
            .map_err(|_| tampered(&generation_path, "can be changed by another account"))?;

        let manifest = read_small(&generation, MANIFEST, MAX_SMALL_FILE_BYTES)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| parse_manifest(&text))
            .ok_or_else(|| {
                tampered(&generation_path.join(MANIFEST), "is missing or was changed")
            })?;

        let uid = sys::effective_uid();
        let mut files = Vec::new();
        for entry in SHIPPED {
            for asset in entry.assets {
                let (folders, leaf) = components(entry.name, asset.name);
                let path = generation_path.join(entry.name).join(asset.name);
                let mut dir: Option<OwnedFd> = None;
                for folder in &folders {
                    let parent = dir.as_ref().unwrap_or(&generation);
                    let next = sys::open_dir_at(parent, folder)
                        .map_err(|_| tampered(&path, "is missing or reached through a link"))?;
                    let stat = sys::fstat(&next).map_err(|error| io_refusal(&path, &error))?;
                    require_private(&stat, &path).map_err(|_| {
                        tampered(&path, "sits in a folder another account can change")
                    })?;
                    dir = Some(next);
                }
                let parent = dir.as_ref().unwrap_or(&generation);
                let mut file = sys::open_file_at(parent, leaf).map_err(|error| {
                    if error.kind() == io::ErrorKind::NotFound {
                        tampered(&path, "is missing")
                    } else {
                        tampered(&path, "is a link or cannot be opened")
                    }
                })?;
                let stat = sys::fstat(&file).map_err(|error| io_refusal(&path, &error))?;
                if !sys::is_file(stat.mode) {
                    return Err(tampered(&path, "is not a plain file"));
                }
                if stat.mode & 0o222 != 0 || stat.uid != uid {
                    return Err(tampered(&path, "can be written to"));
                }
                let recorded = manifest.get(&manifest_key(entry.name, asset.name));
                match recorded {
                    Some((sha, identity)) if sha == asset.sha256 && *identity == stat.identity => {}
                    _ => return Err(tampered(&path, "was replaced after Biorouter wrote it")),
                }
                if stat.size != asset.text.len() as u64 || stat.size > MAX_FILE_BYTES {
                    return Err(tampered(&path, "does not match the copy Biorouter ships"));
                }
                let mut bytes = Vec::with_capacity(asset.text.len());
                (&mut file)
                    .take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| io_refusal(&path, &error))?;
                if sha256_hex(&bytes) != asset.sha256 {
                    return Err(tampered(&path, "does not match the copy Biorouter ships"));
                }
                files.push(HeldFile {
                    skill: entry.name,
                    relative: asset.name,
                    identity: stat.identity,
                });
            }
        }

        Ok(Held {
            root_path: skills_root.to_path_buf(),
            root_id: root_stat.identity,
            assets_id: assets_stat.identity,
            generation_name,
            generation_id: generation_stat.identity,
            files,
            _root: root,
            _assets: assets,
            _generation: generation,
        })
    }

    /// The path still leads to the object that was verified, without
    /// following a link at its last step.
    fn still_names(path: &Path, expected: Identity) -> Result<(), AssetRefusal> {
        match sys::lstat_path(path) {
            Ok(stat) if stat.identity == expected => Ok(()),
            _ => Err(AssetRefusal::Unsafe(format!(
                "{} changed after Biorouter checked it, so no path under it is offered.",
                path.display()
            ))),
        }
    }

    pub(super) fn files(held: &Held) -> Result<Vec<ShippedFile>, AssetRefusal> {
        still_names(&held.root_path, held.root_id)?;
        let assets_path = asset_dir(&held.root_path);
        still_names(&assets_path, held.assets_id)?;
        let generation_path = assets_path.join(&held.generation_name);
        still_names(&generation_path, held.generation_id)?;
        let mut out = Vec::with_capacity(held.files.len());
        for file in &held.files {
            let path = generation_path.join(file.skill).join(file.relative);
            still_names(&path, file.identity)?;
            out.push(ShippedFile {
                skill: file.skill,
                relative: file.relative,
                path,
            });
        }
        Ok(out)
    }

    fn write_refusal(path: &Path, error: &io::Error) -> AssetRefusal {
        if is_read_only_error(error) {
            AssetRefusal::ReadOnly(format!(
                "{} is read-only, so Biorouter could not write a fresh copy of its shipped files \
                 there. The skill still works: the files reach it as text.",
                path.display()
            ))
        } else {
            AssetRefusal::Io(format!(
                "Biorouter could not write its shipped files under {} ({}). The skill still \
                 works: the files reach it as text.",
                path.display(),
                sentence_for(error)
            ))
        }
    }

    fn new_generation_name() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0);
        format!(
            "g-{nanos:016x}{:08x}{:04x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed) & 0xffff
        )
    }

    fn write_new_file(dir: &OwnedFd, name: &str, bytes: &[u8]) -> io::Result<Stat> {
        let mut file = sys::create_file_at(dir, name)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        sys::set_read_only(&file)?;
        sys::fstat(&file)
    }

    /// Open the asset folder, creating it and its marker when it is absent.
    /// An existing folder without the marker is refused unless it is empty
    /// (see [`claim_empty`]).
    fn open_or_create_assets(root: &OwnedFd, skills_root: &Path) -> Result<OwnedFd, AssetRefusal> {
        let path = asset_dir(skills_root);
        let assets = match open_assets(root, skills_root) {
            Ok((assets, _)) => assets,
            Err(AssetRefusal::Missing(_)) => {
                match sys::make_dir_at(root, ASSET_DIR) {
                    Ok(()) => {}
                    // Another start made it first; it is judged below like
                    // any folder that was already there.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(write_refusal(skills_root, &error)),
                }
                open_assets(root, skills_root)?.0
            }
            Err(other) => return Err(other),
        };
        match require_marker(&assets, &path) {
            Ok(()) => Ok(assets),
            Err(AssetRefusal::NotOurs(not_ours)) => {
                claim_empty(&assets, &path, not_ours)?;
                Ok(assets)
            }
            Err(other) => Err(other),
        }
    }

    /// Mark an asset folder that has no marker and holds nothing.
    ///
    /// The folder is made before its marker is written, so a start that
    /// stopped in between (a crash, a kill, a full disk) leaves exactly this,
    /// and so does another start caught between the two steps. Nothing in an
    /// empty folder can be lost, so it is claimed; before this, the disk copy
    /// stayed off until someone deleted the folder. A folder holding anything
    /// is somebody else's and stays refused with `not_ours`.
    fn claim_empty(assets: &OwnedFd, path: &Path, not_ours: String) -> Result<(), AssetRefusal> {
        let names = sys::list_names(assets).map_err(|error| io_refusal(path, &error))?;
        if !names.is_empty() {
            return Err(AssetRefusal::NotOurs(not_ours));
        }
        match write_new_file(assets, OWNERSHIP_MARKER, MARKER_TEXT.as_bytes()) {
            Ok(_) => Ok(()),
            // Another start claimed it between the listing and the write.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                require_marker(assets, path)
            }
            Err(error) => Err(write_refusal(path, &error)),
        }
    }

    pub(super) fn write_generation(skills_root: &Path) -> Result<(), AssetRefusal> {
        let (root, _) = open_root(skills_root)?;
        let assets_path = asset_dir(skills_root);
        let assets = open_or_create_assets(&root, skills_root)?;

        let existing: Vec<String> = sys::list_names(&assets)
            .map_err(|error| io_refusal(&assets_path, &error))?
            .into_iter()
            .filter(|name| is_generation_name(name))
            .collect();
        if existing.len() >= MAX_GENERATIONS {
            return Err(AssetRefusal::Io(format!(
                "{} already holds {} copies of Biorouter's shipped files that could not be \
                 removed. Delete that folder and restart Biorouter to write a fresh one.",
                assets_path.display(),
                existing.len()
            )));
        }

        let name = new_generation_name();
        sys::make_dir_at(&assets, &name).map_err(|error| write_refusal(&assets_path, &error))?;
        let generation = sys::open_dir_at(&assets, &name)
            .map_err(|error| write_refusal(&assets_path, &error))?;
        let generation_path = assets_path.join(&name);

        let mut manifest = String::from(MANIFEST_HEADER);
        manifest.push('\n');
        for entry in SHIPPED {
            for asset in entry.assets {
                let (folders, leaf) = components(entry.name, asset.name);
                let mut dir: Option<OwnedFd> = None;
                for folder in &folders {
                    let parent = dir.as_ref().unwrap_or(&generation);
                    match sys::make_dir_at(parent, folder) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(write_refusal(&generation_path, &error)),
                    }
                    let next = sys::open_dir_at(parent, folder)
                        .map_err(|error| write_refusal(&generation_path, &error))?;
                    dir = Some(next);
                }
                let parent = dir.as_ref().unwrap_or(&generation);
                let stat = write_new_file(parent, leaf, asset.text.as_bytes())
                    .map_err(|error| write_refusal(&generation_path, &error))?;
                manifest.push_str(&format!(
                    "{} {} {} {}\n",
                    asset.sha256,
                    stat.identity.dev,
                    stat.identity.ino,
                    manifest_key(entry.name, asset.name)
                ));
            }
        }
        write_new_file(&generation, MANIFEST, manifest.as_bytes())
            .map_err(|error| write_refusal(&generation_path, &error))?;

        // Switch with one rename, so a reader sees the old copy or the new one.
        let staged = format!("{CURRENT}.{name}");
        write_new_file(&assets, &staged, format!("{name}\n").as_bytes())
            .map_err(|error| write_refusal(&assets_path, &error))?;
        if let Err(error) = sys::rename_at(&assets, &staged, CURRENT) {
            let _ = sys::unlink_at(&assets, &staged, false);
            return Err(write_refusal(&assets_path, &error));
        }

        for old in existing.iter().filter(|old| **old != name) {
            prune_generation(&assets, old);
        }
        Ok(())
    }

    /// Remove what Biorouter knows it wrote in an old generation, through
    /// handles, never following a link. Whatever else is in there, or cannot
    /// be removed, stays.
    fn prune_generation(assets: &OwnedFd, name: &str) {
        if !is_generation_name(name) {
            return;
        }
        match sys::stat_at_nofollow(assets, name) {
            Ok(stat) if sys::is_dir(stat.mode) => {}
            Ok(_) => {
                // A link or a file where a generation was: remove the entry
                // itself, never what it points at.
                let _ = sys::unlink_at(assets, name, false);
                return;
            }
            Err(_) => return,
        }
        let Ok(generation) = sys::open_dir_at(assets, name) else {
            return;
        };
        for entry in SHIPPED {
            for asset in entry.assets {
                let (folders, leaf) = components(entry.name, asset.name);
                let mut stack: Vec<OwnedFd> = Vec::new();
                let mut reached = true;
                for folder in &folders {
                    let parent = stack.last().unwrap_or(&generation);
                    match sys::open_dir_at(parent, folder) {
                        Ok(next) => stack.push(next),
                        Err(_) => {
                            reached = false;
                            break;
                        }
                    }
                }
                if reached {
                    let parent = stack.last().unwrap_or(&generation);
                    let _ = sys::unlink_at(parent, leaf, false);
                }
                // Empty folders go bottom-up; a folder still holding something
                // stays.
                while let Some(dir) = stack.pop() {
                    drop(dir);
                    let depth = stack.len();
                    let parent = stack.last().unwrap_or(&generation);
                    let _ = sys::unlink_at(parent, folders[depth], true);
                }
            }
        }
        let _ = sys::unlink_at(&generation, MANIFEST, false);
        drop(generation);
        let _ = sys::unlink_at(assets, name, true);
    }
}

/// Thin, handle-based wrappers over the POSIX calls the store needs. Every
/// open refuses a link at its last step (`O_NOFOLLOW`) and every name is
/// resolved relative to a held folder.
#[cfg(unix)]
mod sys {
    // `dev_t`, `ino_t`, `mode_t` and `off_t` differ between macOS and Linux,
    // so a cast that is needed on one is a no-op on the other.
    #![allow(clippy::unnecessary_cast, clippy::useless_conversion)]

    use std::ffi::CString;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const DIR_MODE: libc::mode_t = 0o700;
    const CREATE_MODE: libc::mode_t = 0o600;
    const READ_ONLY_MODE: libc::mode_t = 0o444;
    const DIR_FLAGS: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    const MAX_LISTED: usize = 4096;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Identity {
        pub dev: u64,
        pub ino: u64,
    }

    pub(super) struct Stat {
        pub identity: Identity,
        pub mode: u32,
        pub uid: u32,
        pub size: u64,
    }

    fn c_name(bytes: &[u8]) -> io::Result<CString> {
        CString::new(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name held a NUL byte"))
    }

    fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc)
        }
    }

    fn owned(fd: libc::c_int) -> OwnedFd {
        // SAFETY: `fd` was just returned by a successful open and is owned by
        // nothing else.
        unsafe { OwnedFd::from_raw_fd(fd) }
    }

    fn from_stat(st: &libc::stat) -> Stat {
        Stat {
            identity: Identity {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
            },
            mode: st.st_mode as u32,
            uid: st.st_uid as u32,
            size: u64::try_from(st.st_size).unwrap_or(u64::MAX),
        }
    }

    pub(super) fn is_dir(mode: u32) -> bool {
        (mode & (libc::S_IFMT as u32)) == (libc::S_IFDIR as u32)
    }

    pub(super) fn is_file(mode: u32) -> bool {
        (mode & (libc::S_IFMT as u32)) == (libc::S_IFREG as u32)
    }

    pub(super) fn effective_uid() -> u32 {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() as u32 }
    }

    /// Open a folder by path, refusing a link at the last component.
    pub(super) fn open_dir_path(path: &Path) -> io::Result<OwnedFd> {
        let name = c_name(path.as_os_str().as_bytes())?;
        // SAFETY: `name` is a valid NUL-terminated string for the call.
        let fd = check(unsafe { libc::open(name.as_ptr(), DIR_FLAGS) })?;
        Ok(owned(fd))
    }

    pub(super) fn open_dir_at(dir: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
        let name = c_name(name.as_bytes())?;
        // SAFETY: `dir` is an open folder and `name` a valid C string.
        let fd = check(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), DIR_FLAGS) })?;
        Ok(owned(fd))
    }

    pub(super) fn open_file_at(dir: &OwnedFd, name: &str) -> io::Result<std::fs::File> {
        let name = c_name(name.as_bytes())?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: `dir` is an open folder and `name` a valid C string.
        let fd = check(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) })?;
        Ok(std::fs::File::from(owned(fd)))
    }

    /// Create a new file; fails when anything, a link included, has the name.
    pub(super) fn create_file_at(dir: &OwnedFd, name: &str) -> io::Result<std::fs::File> {
        let name = c_name(name.as_bytes())?;
        let flags =
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let mode = libc::c_uint::from(CREATE_MODE);
        // SAFETY: `dir` is an open folder and `name` a valid C string; the mode
        // is passed as the promoted `unsigned int` the variadic call expects.
        let fd = check(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) })?;
        Ok(std::fs::File::from(owned(fd)))
    }

    pub(super) fn make_dir_at(dir: &OwnedFd, name: &str) -> io::Result<()> {
        let name = c_name(name.as_bytes())?;
        // SAFETY: `dir` is an open folder and `name` a valid C string.
        check(unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), DIR_MODE) })?;
        Ok(())
    }

    pub(super) fn fstat(fd: &impl AsRawFd) -> io::Result<Stat> {
        // SAFETY: an all-zero `stat` is a valid value to be overwritten.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is open and `st` is a writable `stat`.
        check(unsafe { libc::fstat(fd.as_raw_fd(), &mut st) })?;
        Ok(from_stat(&st))
    }

    pub(super) fn stat_at_nofollow(dir: &OwnedFd, name: &str) -> io::Result<Stat> {
        let name = c_name(name.as_bytes())?;
        // SAFETY: an all-zero `stat` is a valid value to be overwritten.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `dir` is open, `name` a valid C string, `st` writable.
        check(unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        Ok(from_stat(&st))
    }

    /// `lstat` by path. Used only to compare an identity, never to open.
    pub(super) fn lstat_path(path: &Path) -> io::Result<Stat> {
        let name = c_name(path.as_os_str().as_bytes())?;
        // SAFETY: an all-zero `stat` is a valid value to be overwritten.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `name` is a valid C string and `st` writable.
        check(unsafe { libc::lstat(name.as_ptr(), &mut st) })?;
        Ok(from_stat(&st))
    }

    pub(super) fn unlink_at(dir: &OwnedFd, name: &str, folder: bool) -> io::Result<()> {
        let name = c_name(name.as_bytes())?;
        let flags = if folder { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: `dir` is an open folder and `name` a valid C string.
        check(unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) })?;
        Ok(())
    }

    pub(super) fn rename_at(dir: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
        let from = c_name(from.as_bytes())?;
        let to = c_name(to.as_bytes())?;
        // SAFETY: `dir` is an open folder and both names valid C strings.
        check(unsafe {
            libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr())
        })?;
        Ok(())
    }

    pub(super) fn set_read_only(file: &std::fs::File) -> io::Result<()> {
        // SAFETY: `file` is open for the call.
        check(unsafe { libc::fchmod(file.as_raw_fd(), READ_ONLY_MODE) })?;
        Ok(())
    }

    /// The names in a held folder, read through a duplicate of its handle.
    pub(super) fn list_names(dir: &OwnedFd) -> io::Result<Vec<String>> {
        // SAFETY: `dir` is open; F_DUPFD_CLOEXEC returns a new descriptor.
        let duplicate = check(unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) })?;
        // SAFETY: `duplicate` is a fresh folder descriptor; on success the
        // stream owns it and `closedir` closes it.
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: the stream did not take `duplicate`, so it is ours.
            unsafe { libc::close(duplicate) };
            return Err(error);
        }
        // The duplicate shares the held handle's position, so a second
        // listing through the same handle would start where the first one
        // ended and see nothing. Always read from the start.
        // SAFETY: `stream` is a valid open stream.
        unsafe { libc::rewinddir(stream) };
        let mut names = Vec::new();
        loop {
            // SAFETY: `stream` is a valid open stream.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() || names.len() >= MAX_LISTED {
                break;
            }
            // SAFETY: `readdir` returned a valid entry whose `d_name` is
            // NUL-terminated and lives until the next call on `stream`.
            let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
            if let Ok(name) = name.to_str() {
                if name != "." && name != ".." {
                    names.push(name.to_string());
                }
            }
        }
        // SAFETY: `stream` is open and closed exactly once.
        unsafe { libc::closedir(stream) };
        Ok(names)
    }
}
