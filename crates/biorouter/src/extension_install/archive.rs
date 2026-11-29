//! The one archive entry rule, and the one reader and writer of an extension
//! bundle's archive, shared by every Rust installer: [`super::brxt::BrxtBundle`]
//! (the install transaction, so the CLI, the daemon and the agent's install
//! tool) and the `biorouter serve` browser installer (`routes::shell` in
//! `biorouter-server`).
//!
//! # The rule
//!
//! [`check_entry_names`] is the rule. It is stated once, with its cases, in
//! `archive_entry_cases.json` beside this file, and the desktop app implements
//! it in `checkZipEntryNames` (`ui/desktop/src/utils/safeZip.ts`). Both test
//! suites read that JSON file, so the two implementations cannot drift: a case
//! one of them answers differently fails its suite.
//!
//! It refuses the WHOLE archive, before any entry is read or written, when any
//! entry's name is not one plain relative path (not UTF-8, empty, a NUL or
//! control character, a backslash, a leading `/`, a colon, an empty, `.` or
//! `..` segment, a segment Windows would read as another name), when an entry
//! records a Unix file type other than a file or a folder (a symbolic link, a
//! device, a pipe, a socket), or when two entries name one path on a
//! case-insensitive disk.
//!
//! # One parsed map
//!
//! ⚠ **The bytes that are checked are the bytes that are written.** An
//! installer used to look `manifest.json` up by name (one entry) and then write
//! every entry in order, so a second spelling of the manifest (`./manifest.json`,
//! `x/../manifest.json`, `MANIFEST.JSON`) installed a manifest nobody checked.
//! [`CheckedArchive::read`] reads the file once, checks every name, and holds
//! every entry's bytes; the caller validates from that map and
//! [`CheckedArchive::extract_to`] writes from it. The rule makes every name in
//! the map one path, so `get("manifest.json")` is the entry that lands at
//! `manifest.json`, and after extraction every file is read back and compared
//! with its entry, which catches aliasing no rule over names can see (an
//! existing link inside the install folder, a disk's own folding).

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use unicode_normalization::UnicodeNormalization;

/// The most an archive may expand to, across all its entries, and the most a
/// bundle file may be. Measured while reading, never taken from the sizes the
/// archive declares. The desktop's `MAX_BUNDLE_BYTES` is the same number.
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

/// The Unix file type bits of a mode.
pub const S_IFMT: u32 = 0o170000;
/// A regular file.
pub const S_IFREG: u32 = 0o100000;
/// A folder.
pub const S_IFDIR: u32 = 0o040000;

/// The zip "version made by" system byte that means Unix.
const MADE_BY_UNIX: u8 = 3;

/// Why the rule refused an archive. [`Self::as_str`] is the code the shared
/// case table names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalCode {
    NotUtf8,
    EmptyName,
    Nul,
    ControlCharacter,
    Backslash,
    Absolute,
    Colon,
    EmptySegment,
    DotSegment,
    DotDotSegment,
    TrailingDotOrSpace,
    ReservedName,
    ShortName,
    NotRegular,
    Duplicate,
}

impl RefusalCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotUtf8 => "not-utf8",
            Self::EmptyName => "empty-name",
            Self::Nul => "nul",
            Self::ControlCharacter => "control-character",
            Self::Backslash => "backslash",
            Self::Absolute => "absolute",
            Self::Colon => "colon",
            Self::EmptySegment => "empty-segment",
            Self::DotSegment => "dot-segment",
            Self::DotDotSegment => "dot-dot-segment",
            Self::TrailingDotOrSpace => "trailing-dot-or-space",
            Self::ReservedName => "reserved-name",
            Self::ShortName => "short-name",
            Self::NotRegular => "not-regular",
            Self::Duplicate => "duplicate",
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::NotUtf8 => "its name is not UTF-8",
            Self::EmptyName => "its name is empty",
            Self::Nul => "its name contains a NUL character",
            Self::ControlCharacter => "its name contains a control character",
            Self::Backslash => "its name contains a backslash",
            Self::Absolute => "its name is an absolute path",
            Self::Colon => {
                "its name contains a colon (a drive letter, or a file stream on Windows)"
            }
            Self::EmptySegment => "its name has an empty segment (a doubled '/')",
            Self::DotSegment => "its name has a '.' segment",
            Self::DotDotSegment => "its name has a '..' segment",
            Self::TrailingDotOrSpace => {
                "a segment of its name ends in a dot or a space, which Windows drops"
            }
            Self::ReservedName => "a segment of its name is a Windows device name",
            Self::ShortName => {
                "a segment of its name has the shape of an 8.3 short name, which Windows can \
                 read as another file"
            }
            Self::NotRegular => {
                "it is a symbolic link, a device, a pipe or a socket, not a file or a folder"
            }
            Self::Duplicate => "it names a path another entry names",
        }
    }
}

/// The rule's refusal: the code, the entry it refused, and for a duplicate the
/// earlier entry that names the same path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRefusal {
    pub code: RefusalCode,
    pub entry: String,
    pub other: Option<String>,
}

impl fmt::Display for EntryRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.code, &self.other) {
            (RefusalCode::Duplicate, Some(other)) => write!(
                f,
                "Bundle entries \"{}\" and \"{}\" name one file on a case-insensitive disk",
                other.escape_debug(),
                self.entry.escape_debug()
            ),
            (code, _) => write!(
                f,
                "Bundle entry \"{}\" cannot be extracted safely: {}",
                self.entry.escape_debug(),
                code.reason()
            ),
        }
    }
}

impl std::error::Error for EntryRefusal {}

/// What the rule reads of one entry: its raw name and the Unix file type its
/// archive records for it, if any (the mode's [`S_IFMT`] bits, only when the
/// entry was made by Unix and its external attributes are not 0).
#[derive(Debug, Clone, Copy)]
pub struct EntryName<'a> {
    pub raw: &'a [u8],
    pub unix_type: Option<u32>,
}

/// One segment of a path as the most forgiving disk Biorouter writes to reads
/// it: Unicode compatibility forms (NFKC), then case by Unicode rules (upper,
/// then lower, so U+017F is `s` and `ß` is `ss`), then NFKC again. It folds
/// MORE than any one filesystem, which only refuses more archives. The
/// desktop's `foldSegment` is the same function.
pub fn fold_segment(segment: &str) -> String {
    segment
        .nfkc()
        .collect::<String>()
        .to_uppercase()
        .to_lowercase()
        .nfkc()
        .collect()
}

/// The device names Windows opens in place of a file of that name, with any
/// extension.
const RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "conin$",
    "conout$",
];

fn is_reserved_name(segment: &str) -> bool {
    let folded = fold_segment(segment);
    let stem = folded.split('.').next().unwrap_or_default();
    RESERVED_NAMES.contains(&stem.trim_end_matches(' '))
}

/// An 8.3 short name (`MANIFE~1.JSO`), which Windows can resolve to a long one.
/// Lengths are code points.
fn is_short_name(segment: &str) -> bool {
    let tilde_digit = segment
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit());
    let (stem, extension) = match segment.split_once('.') {
        Some((stem, extension)) => (stem, Some(extension)),
        None => (segment, None),
    };
    tilde_digit
        && (1..=8).contains(&stem.chars().count())
        && extension.is_none_or(|ext| ext.chars().count() <= 3 && !ext.contains('.'))
}

/// The checks of the rule that read one entry alone, in the rule's order.
fn shape_refusal(name: &str, unix_type: Option<u32>) -> Option<RefusalCode> {
    if name.is_empty() {
        return Some(RefusalCode::EmptyName);
    }
    if name.contains('\0') {
        return Some(RefusalCode::Nul);
    }
    if name
        .chars()
        .any(|c| ('\u{1}'..='\u{1f}').contains(&c) || c == '\u{7f}')
    {
        return Some(RefusalCode::ControlCharacter);
    }
    if name.contains('\\') {
        return Some(RefusalCode::Backslash);
    }
    if name.starts_with('/') {
        return Some(RefusalCode::Absolute);
    }
    if name.contains(':') {
        return Some(RefusalCode::Colon);
    }
    let body = name.strip_suffix('/').unwrap_or(name);
    for segment in body.split('/') {
        let code = if segment.is_empty() {
            RefusalCode::EmptySegment
        } else if segment == "." {
            RefusalCode::DotSegment
        } else if segment == ".." {
            RefusalCode::DotDotSegment
        } else if segment.ends_with('.') || segment.ends_with(' ') {
            RefusalCode::TrailingDotOrSpace
        } else if is_reserved_name(segment) {
            RefusalCode::ReservedName
        } else if is_short_name(segment) {
            RefusalCode::ShortName
        } else {
            continue;
        };
        return Some(code);
    }
    if let Some(kind) = unix_type.map(|mode| mode & S_IFMT) {
        if kind != 0 && kind != S_IFREG && kind != S_IFDIR {
            return Some(RefusalCode::NotRegular);
        }
    }
    None
}

/// THE rule (module docs, and `archive_entry_cases.json`): every entry's name,
/// in archive order, or the first refusal. A name that ends in `/` is a folder.
/// The names returned are the raw names, which the rule has made canonical: no
/// `.` or `..` segment, no empty segment, no backslash, and no two of them one
/// path on any disk.
pub fn check_entry_names(entries: &[EntryName<'_>]) -> Result<Vec<String>, EntryRefusal> {
    struct Seen {
        spelling: String,
        folder: bool,
        explicit: bool,
        entry: usize,
    }
    let refuse = |code, entry: &str, other: Option<&str>| EntryRefusal {
        code,
        entry: entry.to_owned(),
        other: other.map(str::to_owned),
    };
    let mut names: Vec<String> = Vec::with_capacity(entries.len());
    let mut paths: HashMap<String, Seen> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let Ok(name) = std::str::from_utf8(entry.raw) else {
            let lossy = String::from_utf8_lossy(entry.raw);
            return Err(refuse(RefusalCode::NotUtf8, &lossy, None));
        };
        if let Some(code) = shape_refusal(name, entry.unix_type) {
            return Err(refuse(code, name, None));
        }
        let is_dir = name.ends_with('/');
        let segments: Vec<&str> = name.strip_suffix('/').unwrap_or(name).split('/').collect();
        let folded: Vec<String> = segments
            .iter()
            .map(|segment| fold_segment(segment))
            .collect();
        for depth in 1..segments.len() {
            let spelling = segments[..depth].join("/");
            match paths.get(&folded[..depth].join("/")) {
                Some(seen) if !seen.folder || seen.spelling != spelling => {
                    return Err(refuse(
                        RefusalCode::Duplicate,
                        name,
                        Some(&names[seen.entry]),
                    ));
                }
                Some(_) => {}
                None => {
                    paths.insert(
                        folded[..depth].join("/"),
                        Seen {
                            spelling,
                            folder: true,
                            explicit: false,
                            entry: index,
                        },
                    );
                }
            }
        }
        let key = folded.join("/");
        let spelling = segments.join("/");
        match paths.get_mut(&key) {
            Some(seen) => {
                if !is_dir || !seen.folder || seen.spelling != spelling || seen.explicit {
                    let other = names[seen.entry].clone();
                    return Err(refuse(RefusalCode::Duplicate, name, Some(&other)));
                }
                seen.explicit = true;
            }
            None => {
                paths.insert(
                    key,
                    Seen {
                        spelling,
                        folder: is_dir,
                        explicit: is_dir,
                        entry: index,
                    },
                );
            }
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

/// One entry of a [`CheckedArchive`]: its checked name (a folder's ends in
/// `/`), and a file's bytes.
#[derive(Debug, Clone)]
pub struct ArchiveEntry {
    pub name: String,
    pub is_dir: bool,
    pub data: Vec<u8>,
}

impl ArchiveEntry {
    /// The entry's path under an install folder. The rule guarantees every
    /// segment is a plain name.
    pub fn relative_path(&self) -> PathBuf {
        self.name
            .strip_suffix('/')
            .unwrap_or(&self.name)
            .split('/')
            .collect()
    }

    /// The entry's bytes as text, for reading a manifest or a skill.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

/// An archive read once and checked by the rule, with every entry's bytes in
/// memory. Validate from it and write from it (module docs).
#[derive(Debug, Clone)]
pub struct CheckedArchive {
    entries: Vec<ArchiveEntry>,
}

impl CheckedArchive {
    /// Read and check the archive at `path`, up to [`MAX_ARCHIVE_BYTES`].
    pub fn read(path: &Path) -> Result<Self> {
        let file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_ARCHIVE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
            bail!("The bundle is larger than {MAX_ARCHIVE_BYTES} bytes");
        }
        Self::from_bytes(&bytes, MAX_ARCHIVE_BYTES)
    }

    /// Check `bytes` as a zip archive, refusing one that expands past
    /// `max_bytes`. The rule runs over every entry's name and type before any
    /// entry's data is read.
    pub fn from_bytes(bytes: &[u8], max_bytes: u64) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|error| anyhow::anyhow!("Not a valid .brxt (zip) bundle: {error}"))?;

        let mut raw = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            let file = archive.by_index_raw(index)?;
            // The "version made by" system byte, which zip 0.6 does not expose:
            // the second byte after the central header's signature.
            let header = usize::try_from(file.central_header_start())?;
            let system = bytes
                .get(header + 5)
                .copied()
                .context("a central directory header is cut short")?;
            let unix_type = if system == MADE_BY_UNIX {
                file.unix_mode().map(|mode| mode & S_IFMT)
            } else {
                None
            };
            raw.push((file.name_raw().to_vec(), unix_type));
        }
        let views: Vec<EntryName<'_>> = raw
            .iter()
            .map(|(name, unix_type)| EntryName {
                raw: name,
                unix_type: *unix_type,
            })
            .collect();
        let names = check_entry_names(&views)?;

        let mut budget = max_bytes;
        let mut entries = Vec::with_capacity(names.len());
        for (index, name) in names.into_iter().enumerate() {
            let is_dir = name.ends_with('/');
            let mut data = Vec::new();
            if !is_dir {
                let mut file = archive
                    .by_index(index)
                    .with_context(|| format!("reading {name} from the bundle"))?;
                file.by_ref()
                    .take(budget.saturating_add(1))
                    .read_to_end(&mut data)
                    .with_context(|| format!("reading {name} from the bundle"))?;
                if data.len() as u64 > budget {
                    bail!("The bundle expands past the {max_bytes} byte limit");
                }
                budget -= data.len() as u64;
            }
            entries.push(ArchiveEntry { name, is_dir, data });
        }
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }

    /// The entry named exactly `name`. Under the rule there is at most one, and
    /// it is the entry that lands at that path.
    pub fn get(&self, name: &str) -> Option<&ArchiveEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// The FILE named exactly `name`.
    pub fn file(&self, name: &str) -> Option<&ArchiveEntry> {
        self.get(name).filter(|entry| !entry.is_dir)
    }

    /// Write every entry under `dest` from this map, then read every file back
    /// and refuse the install when one is not the bytes that were checked.
    ///
    /// An existing link inside `dest` (an earlier install's) is followed only
    /// while it stays inside `dest`.
    pub fn extract_to(&self, dest: &Path) -> Result<()> {
        fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
        let root = fs::canonicalize(dest)?;
        for entry in &self.entries {
            let out_path = extraction_target(&root, &entry.relative_path())?;
            if entry.is_dir {
                fs::create_dir_all(&out_path)?;
                continue;
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out_path, &entry.data)
                .with_context(|| format!("writing {}", out_path.display()))?;
        }
        for entry in self.entries.iter().filter(|entry| !entry.is_dir) {
            let on_disk = fs::read(root.join(entry.relative_path())).ok();
            if on_disk.as_deref() != Some(&entry.data[..]) {
                bail!(
                    "The bundle's {} on disk is not the one that was checked, so another of its \
                     entries names the same file",
                    entry.name
                );
            }
        }
        Ok(())
    }
}

/// Where `relative` lands under `root`, following an existing component only
/// while it stays inside `root` (`root` is canonical).
fn extraction_target(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut target = root.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => target.push(part),
            _ => bail!("Unsafe path in bundle: {}", relative.display()),
        }
        match fs::symlink_metadata(&target) {
            Ok(_) => {
                target = fs::canonicalize(&target)
                    .with_context(|| format!("resolving {}", target.display()))?;
                if !target.starts_with(root) {
                    bail!(
                        "Bundle path leaves the extension directory: {}",
                        relative.display()
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[derive(serde::Deserialize)]
    struct Table {
        version: u32,
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        label: String,
        entries: Vec<CaseEntry>,
        refused: Option<CaseRefusal>,
    }

    #[derive(serde::Deserialize)]
    struct CaseEntry {
        name: Option<String>,
        name_hex: Option<String>,
        #[serde(rename = "type")]
        kind: Option<String>,
    }

    #[derive(serde::Deserialize)]
    struct CaseRefusal {
        code: String,
        entry: Option<String>,
        other: Option<String>,
    }

    fn unix_type(kind: &str) -> u32 {
        match kind {
            "file" => S_IFREG,
            "directory" => S_IFDIR,
            "symlink" => 0o120000,
            "fifo" => 0o010000,
            "char-device" => 0o020000,
            "block-device" => 0o060000,
            "socket" => 0o140000,
            other => panic!("unknown entry type {other} in the case table"),
        }
    }

    fn raw_name(entry: &CaseEntry) -> Vec<u8> {
        match (&entry.name, &entry.name_hex) {
            (Some(name), None) => name.as_bytes().to_vec(),
            (None, Some(hex)) => hex
                .as_bytes()
                .chunks(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect(),
            _ => panic!("a case entry has exactly one of name and name_hex"),
        }
    }

    /// The shared table (`archive_entry_cases.json`), which the desktop's
    /// `safeZip.rule.test.ts` reads too: both implementations give every case
    /// the same answer, code, entry and earlier entry included.
    #[test]
    fn every_case_of_the_shared_table() {
        let table: Table = serde_json::from_str(include_str!("archive_entry_cases.json")).unwrap();
        assert_eq!(table.version, 1);
        assert!(table.cases.len() > 40, "the table lost its cases");
        for case in &table.cases {
            let raw: Vec<(Vec<u8>, Option<u32>)> = case
                .entries
                .iter()
                .map(|entry| (raw_name(entry), entry.kind.as_deref().map(unix_type)))
                .collect();
            let views: Vec<EntryName<'_>> = raw
                .iter()
                .map(|(name, kind)| EntryName {
                    raw: name,
                    unix_type: *kind,
                })
                .collect();
            let result = check_entry_names(&views);
            match (&case.refused, result) {
                (None, Ok(names)) => assert_eq!(names.len(), case.entries.len(), "{}", case.label),
                (None, Err(refusal)) => panic!("{}: refused {refusal:?}", case.label),
                (Some(expected), Ok(_)) => {
                    panic!("{}: accepted, expected {}", case.label, expected.code)
                }
                (Some(expected), Err(refusal)) => {
                    assert_eq!(refusal.code.as_str(), expected.code, "{}", case.label);
                    if let Some(entry) = &expected.entry {
                        assert_eq!(&refusal.entry, entry, "{}", case.label);
                    }
                    assert_eq!(refusal.other, expected.other, "{}", case.label);
                }
            }
        }
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::FileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// The reader feeds the rule what the archive records: a symbolic link
    /// entry (zip's own `add_symlink`, Unix mode `0o120000`) is refused before
    /// its data, the link's target, is read.
    #[test]
    fn a_symbolic_link_entry_is_refused_by_the_reader() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::FileOptions::default();
        writer.start_file("manifest.json", options).unwrap();
        writer.write_all(b"{}").unwrap();
        writer
            .add_symlink("src/link.py", "/etc/passwd", options)
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let error = CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES).unwrap_err();
        let refusal = error
            .downcast_ref::<EntryRefusal>()
            .expect("the rule refused");
        assert_eq!(refusal.code, RefusalCode::NotRegular);
        assert_eq!(refusal.entry, "src/link.py");
    }

    /// Two entries of one name: zip's own name lookup returns only one of them,
    /// and the reader iterates the central directory by index, so the second
    /// is seen and refused. The archive is written with a placeholder name of
    /// the same length, renamed in both of its headers afterwards, as a
    /// hostile archive carries it.
    #[test]
    fn the_same_name_twice_is_refused_by_the_reader() {
        let mut bytes = zip_of(&[("manifest.json", b"{\"a\":1}"), ("manifest.jsoX", b"{}")]);
        let (needle, replacement) = (b"manifest.jsoX", b"manifest.json");
        let mut renamed = 0;
        while let Some(at) = bytes
            .windows(needle.len())
            .position(|window| window == needle)
        {
            bytes[at..at + needle.len()].copy_from_slice(replacement);
            renamed += 1;
        }
        assert_eq!(renamed, 2, "the local and the central header");
        let error = CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES).unwrap_err();
        let refusal = error
            .downcast_ref::<EntryRefusal>()
            .expect("the rule refused");
        assert_eq!(refusal.code, RefusalCode::Duplicate);
        assert_eq!(refusal.other.as_deref(), Some("manifest.json"));
    }

    #[test]
    fn an_archive_that_expands_past_the_limit_is_refused() {
        let bytes = zip_of(&[("a.txt", &[b'a'; 64]), ("b.txt", &[b'b'; 64])]);
        assert!(CheckedArchive::from_bytes(&bytes, 100).is_err());
        assert!(CheckedArchive::from_bytes(&bytes, 128).is_ok());
    }

    /// What `get` finds is what lands at that path, and extraction writes the
    /// map it was read into.
    #[test]
    fn extraction_writes_the_checked_map() {
        let bytes = zip_of(&[
            ("manifest.json", b"{\"name\":\"checked\"}"),
            ("src/", b""),
            ("src/main.py", b"pass\n"),
        ]);
        let archive = CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES).unwrap();
        assert_eq!(
            archive.file("manifest.json").unwrap().data,
            b"{\"name\":\"checked\"}"
        );
        assert!(archive.file("src/").is_none());
        let dir = tempfile::tempdir().unwrap();
        archive.extract_to(dir.path()).unwrap();
        assert_eq!(
            fs::read(dir.path().join("manifest.json")).unwrap(),
            b"{\"name\":\"checked\"}"
        );
        assert_eq!(fs::read(dir.path().join("src/main.py")).unwrap(), b"pass\n");
    }

    /// The read-back: an existing link inside the folder (which extraction
    /// follows, since it stays inside) carries a later entry onto a file an
    /// earlier entry wrote, and the install is refused.
    #[cfg(unix)]
    #[test]
    fn extraction_refuses_when_a_written_file_is_not_its_entry() {
        let bytes = zip_of(&[
            ("manifest.json", b"checked"),
            ("alias.txt", b"written over"),
        ]);
        let archive = CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES).unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("manifest.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("manifest.json"),
            dir.path().join("alias.txt"),
        )
        .unwrap();
        let error = archive.extract_to(dir.path()).unwrap_err().to_string();
        assert!(error.contains("manifest.json"), "{error}");
    }
}
