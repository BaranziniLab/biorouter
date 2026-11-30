//! The one archive entry rule, and the one reader and writer of an extension
//! bundle's archive, shared by every Rust installer: [`super::brxt::BrxtBundle`]
//! (the install transaction, so the CLI, the daemon and the agent's install
//! tool) and the `biorouter serve` browser installer (`routes::shell` in
//! `biorouter-server`).
//!
//! # The rule
//!
//! [`check_layout`] and [`check_entry_names`] are the rule. It is stated once,
//! with its cases, in `archive_entry_cases.json` beside this file, and the
//! desktop app implements it in `checkZipLayout` and `checkZipEntryNames`
//! (`ui/desktop/src/utils/safeZip.ts`). Both test suites read that JSON file,
//! so the two implementations cannot drift: a case one of them answers
//! differently fails its suite.
//!
//! It refuses the WHOLE archive, before any entry is read or written:
//!
//! - when the archive's local records do not fill the space before its directory ([`check_layout`]: bytes before or after the archive,
//!   a second central directory, zip64, a local header that disagrees with
//!   its central header, an Info-ZIP Unicode path). zip 0.6 found the central
//!   directory by its position and adm-zip by the offset the archive records,
//!   so one file installed two different bundles depending on the installer;
//! - when any entry's name is not one plain relative ASCII path (longer than
//!   1024 bytes, not UTF-8, empty, a NUL or control character, a character
//!   outside ASCII, a backslash, a leading `/`, a colon, an empty, `.` or `..`
//!   segment, a segment Windows would read as another name, a segment longer
//!   than a disk holds), when an entry records a Unix file type other than a
//!   file or a folder (a symbolic link, a device, a pipe, a socket), or when
//!   two entries name one path on a case-insensitive disk.
//!
//! The reader then refuses an encrypted entry and a compression method other
//! than stored or deflate before any data is read, and measures every entry
//! while it inflates: a deflate stream that never ends, a size other than the
//! declared one and a checksum mismatch are unreadable. Both readers parse the
//! archive themselves from its bytes, by the same steps, so neither trusts a
//! zip library's own idea of where the entries are.
//!
//! ⚠ **Names are ASCII.** Case folding and compatibility forms outside ASCII
//! differ between disks, Unicode versions and the runtimes that implement them
//! (the daemon's Rust, the desktop's Electron and the test runner's Node each
//! shipped a different Unicode), so a fold over full Unicode answered
//! differently on each side. An ASCII name folds by one fixed table.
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
//! `manifest.json`. [`CheckedArchive::extract_to`] resolves every target before
//! it writes anything, never writes through what the folder already holds, and
//! reads every file back; [`CheckedArchive::install_into`] puts the folder back
//! when any of that fails.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};

/// The most an archive may expand to, across all its entries, and the most a
/// bundle file may be: 256 MiB. Measured while reading, never taken from the
/// sizes the archive declares. The desktop's `MAX_BUNDLE_BYTES` is the same
/// number.
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

const MAX_ENTRIES: usize = 8192;
const MAX_PATH_NODES: usize = 16384;
const DIRECTORY_CHARGE: u64 = 4096;
const DATA_DESCRIPTOR: u16 = 1 << 3;
const DESCRIPTOR_SIGNATURE: u32 = 0x0807_4b50;

/// The Unix file type bits of a mode.
pub const S_IFMT: u32 = 0o170000;
/// A regular file.
pub const S_IFREG: u32 = 0o100000;
/// A folder.
pub const S_IFDIR: u32 = 0o040000;

/// The zip "version made by" system bytes whose external attributes carry a
/// Unix mode in their high 16 bits: Unix (3) and OS X (19).
const MADE_BY_UNIX: u8 = 3;
const MADE_BY_OSX: u8 = 19;

/// The longest name, in bytes, the rule reads at all. Checked before anything
/// else reads the name, so no later check does work that grows with a hostile
/// name's length (a 64 KiB name of one-letter segments cost the old reader
/// gigabytes).
pub const MAX_NAME_BYTES: usize = 1024;

/// The longest segment, in bytes, that every disk Biorouter writes to holds as
/// one name.
pub const MAX_SEGMENT_BYTES: usize = 255;

/// The two compression methods both readers inflate the same way.
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;

/// The zip records the layout check reads, and their fixed lengths.
const END_SIGNATURE: u32 = 0x0605_4b50;
const END_LEN: usize = 22;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const CENTRAL_LEN: usize = 46;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const LOCAL_LEN: usize = 30;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_LOCATOR_LEN: usize = 20;
/// Extra field records the layout refuses: zip64 sizes, and an Info-ZIP
/// Unicode path, which some readers use in place of the entry's name.
const EXTRA_ZIP64: u16 = 0x0001;
const EXTRA_UNICODE_PATH: u16 = 0x7075;

/// Why the rule refused an archive. [`Self::as_str`] is the code the shared
/// case table names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalCode {
    /// The archive's layout, before any name is read.
    Layout,
    StructureLimit,
    LongName,
    NotUtf8,
    EmptyName,
    Nul,
    ControlCharacter,
    NonAscii,
    Backslash,
    Absolute,
    Colon,
    EmptySegment,
    DotSegment,
    DotDotSegment,
    TrailingDotOrSpace,
    ReservedName,
    ShortName,
    LongSegment,
    NotRegular,
    Duplicate,
    /// The reader's refusals, after the rule over names.
    Encrypted,
    UnsupportedMethod,
    TooLarge,
    Unreadable,
}

impl RefusalCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::StructureLimit => "structure-limit",
            Self::LongName => "long-name",
            Self::NotUtf8 => "not-utf8",
            Self::EmptyName => "empty-name",
            Self::Nul => "nul",
            Self::ControlCharacter => "control-character",
            Self::NonAscii => "non-ascii",
            Self::Backslash => "backslash",
            Self::Absolute => "absolute",
            Self::Colon => "colon",
            Self::EmptySegment => "empty-segment",
            Self::DotSegment => "dot-segment",
            Self::DotDotSegment => "dot-dot-segment",
            Self::TrailingDotOrSpace => "trailing-dot-or-space",
            Self::ReservedName => "reserved-name",
            Self::ShortName => "short-name",
            Self::LongSegment => "long-segment",
            Self::NotRegular => "not-regular",
            Self::Duplicate => "duplicate",
            Self::Encrypted => "encrypted",
            Self::UnsupportedMethod => "unsupported-method",
            Self::TooLarge => "too-large",
            Self::Unreadable => "unreadable",
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Layout => "the archive has an inconsistent ZIP layout",
            Self::StructureLimit => "it has too many entries or filesystem paths",
            Self::LongName => "its name is longer than 1024 bytes",
            Self::NotUtf8 => "its name is not UTF-8",
            Self::EmptyName => "its name is empty",
            Self::Nul => "its name contains a NUL character",
            Self::ControlCharacter => "its name contains a control character",
            Self::NonAscii => "its name contains a character outside ASCII",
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
            Self::LongSegment => "a segment of its name is longer than 255 bytes",
            Self::NotRegular => {
                "it is a symbolic link, a device, a pipe or a socket, not a file or a folder"
            }
            Self::Duplicate => "it names a path another entry names",
            Self::Encrypted => "it is encrypted",
            Self::UnsupportedMethod => "it is compressed by a method other than stored or deflate",
            Self::TooLarge => "it expands the bundle past its byte limit",
            Self::Unreadable => {
                "its data does not inflate to its end, is not its declared size, or does not \
                 match its checksum"
            }
        }
    }
}

/// The rule's refusal: the code, the entry it refused (empty for a layout
/// refusal of the whole archive), for a duplicate the earlier entry that names
/// the same path, and for a layout refusal what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRefusal {
    pub code: RefusalCode,
    pub entry: String,
    pub other: Option<String>,
    pub detail: Option<&'static str>,
}

impl EntryRefusal {
    fn new(code: RefusalCode, entry: &str) -> Self {
        Self {
            code,
            entry: entry.to_owned(),
            other: None,
            detail: None,
        }
    }

    fn layout(entry: &[u8], detail: &'static str) -> Self {
        Self {
            code: RefusalCode::Layout,
            entry: String::from_utf8_lossy(entry).into_owned(),
            other: None,
            detail: Some(detail),
        }
    }
}

impl fmt::Display for EntryRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.code, &self.other) {
            (RefusalCode::Layout, _) => {
                write!(
                    f,
                    "The bundle cannot be installed safely: {}",
                    self.code.reason()
                )?;
                if let Some(detail) = self.detail {
                    write!(f, " ({detail})")?;
                }
                if !self.entry.is_empty() {
                    write!(f, ", at entry \"{}\"", self.entry.escape_debug())?;
                }
                Ok(())
            }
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

/// One segment of a path as a case-insensitive disk reads it. The rule admits
/// only ASCII names, so this is ASCII lower case (`A` to `Z` become `a` to `z`,
/// nothing else changes), one fixed table every disk and runtime agrees on.
/// The desktop's `foldSegment` is the same function.
pub fn fold_segment(segment: &str) -> String {
    segment.to_ascii_lowercase()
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
        && (1..=8).contains(&stem.len())
        && extension.is_none_or(|ext| ext.len() <= 3 && !ext.contains('.'))
}

/// The checks of the rule that read one entry alone, in the rule's order,
/// after the name's length and encoding.
fn shape_refusal(name: &str, unix_type: Option<u32>) -> Option<RefusalCode> {
    if name.is_empty() {
        return Some(RefusalCode::EmptyName);
    }
    if name.contains('\0') {
        return Some(RefusalCode::Nul);
    }
    if name
        .bytes()
        .any(|b| (0x01..=0x1f).contains(&b) || b == 0x7f)
    {
        return Some(RefusalCode::ControlCharacter);
    }
    if !name.is_ascii() {
        return Some(RefusalCode::NonAscii);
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
        } else if segment.len() > MAX_SEGMENT_BYTES {
            RefusalCode::LongSegment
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

/// THE rule over names (module docs, and `archive_entry_cases.json`): every
/// entry's name, in archive order, or the first refusal. A name that ends in
/// `/` is a folder. The names returned are the raw names, which the rule has
/// made canonical: ASCII, no `.` or `..` segment, no empty segment, no
/// backslash, and no two of them one path on any disk.
///
/// Linear in the archive's name bytes: every path the archive names is one
/// node, keyed by its parent node and its folded last segment, so no path is
/// rebuilt from its prefix (the old check joined every prefix of every name,
/// which grew with the square of a name's segment count).
pub fn check_entry_names(entries: &[EntryName<'_>]) -> Result<Vec<String>, EntryRefusal> {
    checked_names(entries, MAX_PATH_NODES).map(|(names, _)| names)
}

fn checked_names(
    entries: &[EntryName<'_>],
    max_nodes: usize,
) -> Result<(Vec<String>, u64), EntryRefusal> {
    if entries.len() > MAX_ENTRIES {
        return Err(EntryRefusal::new(RefusalCode::StructureLimit, ""));
    }
    let mut directories = 0;
    /// One path the archive names: its raw last segment, whether it is a
    /// folder, whether a folder entry names it, and the entry that named it
    /// first.
    struct Node {
        spelling: String,
        folder: bool,
        explicit: bool,
        entry: usize,
    }
    const ROOT: usize = usize::MAX;
    let mut names: Vec<String> = Vec::with_capacity(entries.len());
    let mut nodes: Vec<Node> = Vec::new();
    let mut children: HashMap<(usize, String), usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.raw.len() > MAX_NAME_BYTES {
            let lossy = String::from_utf8_lossy(entry.raw);
            return Err(EntryRefusal::new(RefusalCode::LongName, &lossy));
        }
        let Ok(name) = std::str::from_utf8(entry.raw) else {
            let lossy = String::from_utf8_lossy(entry.raw);
            return Err(EntryRefusal::new(RefusalCode::NotUtf8, &lossy));
        };
        if let Some(code) = shape_refusal(name, entry.unix_type) {
            return Err(EntryRefusal::new(code, name));
        }
        let is_dir = name.ends_with('/');
        let segments: Vec<&str> = name.strip_suffix('/').unwrap_or(name).split('/').collect();
        let last = segments.len() - 1;
        let mut parent = ROOT;
        for (depth, segment) in segments.iter().enumerate() {
            let is_last = depth == last;
            let key = (parent, fold_segment(segment));
            match children.get(&key) {
                Some(&found) => {
                    let node = &mut nodes[found];
                    let clash = if is_last {
                        !is_dir || !node.folder || node.spelling != *segment || node.explicit
                    } else {
                        !node.folder || node.spelling != *segment
                    };
                    if clash {
                        return Err(EntryRefusal {
                            code: RefusalCode::Duplicate,
                            entry: name.to_owned(),
                            other: Some(names[node.entry].clone()),
                            detail: None,
                        });
                    }
                    if is_last {
                        node.explicit = true;
                    }
                    parent = found;
                }
                None => {
                    if nodes.len() >= max_nodes {
                        return Err(EntryRefusal::new(RefusalCode::StructureLimit, name));
                    }
                    if !is_last || is_dir {
                        directories += 1;
                    }
                    nodes.push(Node {
                        spelling: (*segment).to_owned(),
                        folder: !is_last || is_dir,
                        explicit: is_last && is_dir,
                        entry: index,
                    });
                    parent = nodes.len() - 1;
                    children.insert(key, parent);
                }
            }
        }
        names.push(name.to_owned());
    }
    Ok((names, directories))
}

/// One entry as the archive's layout records it: what its central header says,
/// and where its data starts.
#[derive(Debug, Clone)]
struct LaidOutEntry {
    central_offset: usize,
    name: Vec<u8>,
    /// The high byte of "version made by".
    system: u8,
    flags: u16,
    method: u16,
    crc: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    external_attributes: u32,
    local_offset: u32,
    data_start: usize,
}

impl LaidOutEntry {
    /// The Unix file type the entry records, read as the desktop reads it.
    fn unix_type(&self) -> Option<u32> {
        match self.system {
            MADE_BY_UNIX | MADE_BY_OSX if self.external_attributes != 0 => {
                Some((self.external_attributes >> 16) & S_IFMT)
            }
            _ => None,
        }
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The records of one extra field, judged: each record fits inside the field
/// and consumes it completely, and none is zip64 or an Info-ZIP
/// Unicode path.
fn extra_field_refusal(extra: &[u8]) -> Option<&'static str> {
    let mut at = 0;
    while extra.len() - at >= 4 {
        let id = u16_at(extra, at);
        let size = usize::from(u16_at(extra, at + 2));
        if at + 4 + size > extra.len() {
            return Some("an extra field record runs past its extra field");
        }
        if id == EXTRA_ZIP64 {
            return Some("an entry carries zip64 sizes");
        }
        if id == EXTRA_UNICODE_PATH {
            return Some(
                "an entry carries an Info-ZIP Unicode path, which some readers use in place of \
                 its name",
            );
        }
        at += 4 + size;
    }
    (at != extra.len()).then_some("an extra field has an incomplete record header")
}

/// The whole archive's layout refusal, which names no entry.
fn whole_layout(detail: &'static str) -> EntryRefusal {
    EntryRefusal::layout(b"", detail)
}

/// THE layout check (the first line of the shared table's rule), over the
/// archive's bytes before any entry data is read. The desktop checks the same
/// end record, central directory, local headers and boundaries between records.
fn check_layout(bytes: &[u8]) -> Result<Vec<LaidOutEntry>, EntryRefusal> {
    let (end, total, directory_offset) = end_record(bytes)?;
    if usize::from(total) > MAX_ENTRIES {
        return Err(EntryRefusal::new(RefusalCode::StructureLimit, ""));
    }
    let mut entries = central_headers(bytes, end, total, directory_offset)?;
    check_local_headers(bytes, directory_offset, &mut entries)?;
    check_record_boundaries(bytes, directory_offset, &entries)?;
    Ok(entries)
}

/// The layout's end record: its position, its entry count and the central
/// directory's offset, once it is the record nearest the end (as every reader
/// that scans from the end finds it), its comment ends the file exactly, the
/// archive is not zip64 and is on one disk, and the central directory ends
/// exactly where the record starts.
fn end_record(bytes: &[u8]) -> Result<(usize, u16, usize), EntryRefusal> {
    if bytes.len() < END_LEN {
        return Err(whole_layout("it is too short to be a zip archive"));
    }
    let last = bytes.len() - END_LEN;
    let lowest = last.saturating_sub(usize::from(u16::MAX));
    let end = (lowest..=last)
        .rev()
        .find(|&at| u32_at(bytes, at) == END_SIGNATURE)
        .ok_or_else(|| whole_layout("it has no end of central directory record"))?;
    if end + END_LEN + usize::from(u16_at(bytes, end + 20)) != bytes.len() {
        return Err(whole_layout(
            "bytes follow its end of central directory record",
        ));
    }
    let (disk, directory_disk) = (u16_at(bytes, end + 4), u16_at(bytes, end + 6));
    let (on_this_disk, total) = (u16_at(bytes, end + 8), u16_at(bytes, end + 10));
    let directory_size = u32_at(bytes, end + 12);
    let directory_offset = u32_at(bytes, end + 16);
    let zip64_locator = end >= ZIP64_LOCATOR_LEN
        && u32_at(bytes, end - ZIP64_LOCATOR_LEN) == ZIP64_LOCATOR_SIGNATURE;
    if zip64_locator
        || total == u16::MAX
        || on_this_disk == u16::MAX
        || directory_size == u32::MAX
        || directory_offset == u32::MAX
    {
        return Err(whole_layout("it is a zip64 archive"));
    }
    if disk != 0 || directory_disk != 0 || on_this_disk != total {
        return Err(whole_layout("it spans more than one disk"));
    }
    let directory_offset = directory_offset as usize;
    if directory_offset + directory_size as usize != end {
        return Err(whole_layout(
            "its central directory does not end where its end record starts (bytes before the \
             archive, or a second central directory)",
        ));
    }
    Ok((end, total, directory_offset))
}

/// The layout's central directory, from `directory_offset` to `end`: `total`
/// headers that fill it exactly, none zip64 or on another disk, and none whose
/// extra field fails [`extra_field_refusal`].
fn central_headers(
    bytes: &[u8],
    end: usize,
    total: u16,
    directory_offset: usize,
) -> Result<Vec<LaidOutEntry>, EntryRefusal> {
    let mut entries = Vec::with_capacity(usize::from(total));
    let mut at = directory_offset;
    for _ in 0..total {
        if at + CENTRAL_LEN > end || u32_at(bytes, at) != CENTRAL_SIGNATURE {
            return Err(whole_layout(
                "its central directory holds fewer headers than its end record counts",
            ));
        }
        let name_len = usize::from(u16_at(bytes, at + 28));
        let extra_len = usize::from(u16_at(bytes, at + 30));
        let comment_len = usize::from(u16_at(bytes, at + 32));
        let header_end = at + CENTRAL_LEN + name_len + extra_len + comment_len;
        if header_end > end {
            return Err(whole_layout(
                "a central directory header runs past the central directory",
            ));
        }
        let name = &bytes[at + CENTRAL_LEN..at + CENTRAL_LEN + name_len];
        let extra = &bytes[at + CENTRAL_LEN + name_len..at + CENTRAL_LEN + name_len + extra_len];
        let entry = LaidOutEntry {
            central_offset: at,
            name: name.to_vec(),
            system: bytes[at + 5],
            flags: u16_at(bytes, at + 8),
            method: u16_at(bytes, at + 10),
            crc: u32_at(bytes, at + 16),
            compressed_size: u32_at(bytes, at + 20),
            uncompressed_size: u32_at(bytes, at + 24),
            external_attributes: u32_at(bytes, at + 38),
            local_offset: u32_at(bytes, at + 42),
            data_start: 0,
        };
        let disk_start = u16_at(bytes, at + 34);
        if entry.compressed_size == u32::MAX
            || entry.uncompressed_size == u32::MAX
            || entry.local_offset == u32::MAX
            || disk_start == u16::MAX
        {
            return Err(EntryRefusal::layout(name, "an entry is zip64"));
        }
        if disk_start != 0 {
            return Err(EntryRefusal::layout(name, "an entry is on another disk"));
        }
        if let Some(detail) = extra_field_refusal(extra) {
            return Err(EntryRefusal::layout(name, detail));
        }
        entries.push(entry);
        at = header_end;
    }
    if at != end {
        return Err(whole_layout(
            "its central directory holds more than its end record counts",
        ));
    }
    Ok(entries)
}

/// The layout's local headers: each entry's lies before the central directory,
/// names the same bytes and records the same method as its central header, has
/// an extra field that passes [`extra_field_refusal`], and its data ends before
/// the central directory. Sets each entry's `data_start`.
fn check_local_headers(
    bytes: &[u8],
    directory_offset: usize,
    entries: &mut [LaidOutEntry],
) -> Result<(), EntryRefusal> {
    for entry in entries {
        let name = &entry.name;
        let local = entry.local_offset as usize;
        if local + LOCAL_LEN > directory_offset || u32_at(bytes, local) != LOCAL_SIGNATURE {
            return Err(EntryRefusal::layout(
                name,
                "an entry's local header is missing",
            ));
        }
        let local_name_len = usize::from(u16_at(bytes, local + 26));
        let local_extra_len = usize::from(u16_at(bytes, local + 28));
        let data_start = local + LOCAL_LEN + local_name_len + local_extra_len;
        if data_start > directory_offset {
            return Err(EntryRefusal::layout(
                name,
                "an entry's local header runs into the central directory",
            ));
        }
        if bytes[local + LOCAL_LEN..local + LOCAL_LEN + local_name_len] != name[..] {
            return Err(EntryRefusal::layout(
                name,
                "an entry's local header names another file",
            ));
        }
        if u16_at(bytes, local + 8) != entry.method {
            return Err(EntryRefusal::layout(
                name,
                "an entry's local header records another compression method",
            ));
        }
        let central = entry.central_offset;
        let descriptor = entry.flags & DATA_DESCRIPTOR != 0;
        let local_values = [
            (14, entry.crc),
            (18, entry.compressed_size),
            (22, entry.uncompressed_size),
        ];
        if bytes[local + 4..local + 14] != bytes[central + 6..central + 16]
            || local_values.iter().any(|&(at, expected)| {
                let value = u32_at(bytes, local + at);
                value != expected && !(descriptor && value == 0)
            })
        {
            return Err(EntryRefusal::layout(
                name,
                "the local and central header fields disagree",
            ));
        }
        let local_extra = &bytes[local + LOCAL_LEN + local_name_len..data_start];
        if let Some(detail) = extra_field_refusal(local_extra) {
            return Err(EntryRefusal::layout(name, detail));
        }
        if data_start + entry.compressed_size as usize > directory_offset {
            return Err(EntryRefusal::layout(
                name,
                "an entry's data runs into the central directory",
            ));
        }
        entry.data_start = data_start;
    }
    Ok(())
}

/// In physical order the local records, including any data descriptors, must
/// fill the whole interval before the directory. Central directory order may differ.
fn check_record_boundaries(
    bytes: &[u8],
    directory_offset: usize,
    entries: &[LaidOutEntry],
) -> Result<(), EntryRefusal> {
    let mut physical: Vec<_> = entries.iter().collect();
    physical.sort_unstable_by_key(|entry| entry.local_offset);
    if physical
        .first()
        .map_or(directory_offset, |entry| entry.local_offset as usize)
        != 0
    {
        return Err(whole_layout(
            "the first local record does not start at offset zero",
        ));
    }
    for (index, entry) in physical.iter().enumerate() {
        let end = physical
            .get(index + 1)
            .map_or(directory_offset, |next| next.local_offset as usize);
        let data_end = entry.data_start + entry.compressed_size as usize;
        if entry.flags & DATA_DESCRIPTOR == 0 {
            if data_end != end {
                return Err(EntryRefusal::layout(
                    &entry.name,
                    "the local records are not contiguous",
                ));
            }
            continue;
        }
        let descriptor = match end.checked_sub(data_end) {
            Some(12) => data_end,
            Some(16) if u32_at(bytes, data_end) == DESCRIPTOR_SIGNATURE => data_end + 4,
            _ => {
                return Err(EntryRefusal::layout(
                    &entry.name,
                    "an entry has an invalid data descriptor",
                ))
            }
        };
        if u32_at(bytes, descriptor) != entry.crc
            || u32_at(bytes, descriptor + 4) != entry.compressed_size
            || u32_at(bytes, descriptor + 8) != entry.uncompressed_size
        {
            return Err(EntryRefusal::layout(
                &entry.name,
                "an entry's data descriptor disagrees with its central header",
            ));
        }
    }
    Ok(())
}

/// A deflate stream's bytes, inflated to its end: more than `budget` bytes is
/// [`RefusalCode::TooLarge`], measured while inflating; input that ends before
/// the stream does, or that does not inflate, is [`RefusalCode::Unreadable`].
/// A stream must consume exactly the compressed bytes its entry claims.
fn inflate(compressed: &[u8], budget: u64) -> Result<Vec<u8>, RefusalCode> {
    use flate2::{Decompress, FlushDecompress, Status};
    let limit = budget.saturating_add(1);
    let mut inflater = Decompress::new(false);
    let mut out: Vec<u8> = Vec::new();
    loop {
        if out.len() == out.capacity() {
            let len = out.len() as u64;
            if len >= limit {
                return Err(RefusalCode::TooLarge);
            }
            let room = (limit - len).min(len.max(64 * 1024));
            out.reserve_exact(usize::try_from(room).map_err(|_| RefusalCode::TooLarge)?);
        }
        let before = (inflater.total_in(), inflater.total_out());
        let consumed = usize::try_from(inflater.total_in()).map_err(|_| RefusalCode::Unreadable)?;
        let status = inflater
            .decompress_vec(&compressed[consumed..], &mut out, FlushDecompress::Finish)
            .map_err(|_| RefusalCode::Unreadable)?;
        if status == Status::StreamEnd {
            if inflater.total_in() != compressed.len() as u64 {
                return Err(RefusalCode::Unreadable);
            }
            break;
        }
        let stalled = (inflater.total_in(), inflater.total_out()) == before;
        if stalled && out.len() < out.capacity() {
            // Room to write and nothing read or written: the input ended
            // before the stream did.
            return Err(RefusalCode::Unreadable);
        }
    }
    if out.len() as u64 > budget {
        return Err(RefusalCode::TooLarge);
    }
    Ok(out)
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

/// Package backups copy links as links, so the directory being installed must be real.
pub(crate) fn check_package_root(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "The package root must be a directory and cannot be a link"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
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
    /// `max_bytes`. The layout is checked over the bytes, then the rule runs
    /// over every entry's name and type, and the reader refuses an encrypted
    /// entry or an unsupported method, all before any entry's data is read.
    /// The archive is parsed here, from its bytes, by the steps the desktop's
    /// `readCheckedZip` takes; no zip library decides where an entry is.
    pub fn from_bytes(bytes: &[u8], max_bytes: u64) -> Result<Self> {
        let laid_out = check_layout(bytes)?;
        let views: Vec<EntryName<'_>> = laid_out
            .iter()
            .map(|entry| EntryName {
                raw: &entry.name,
                unix_type: entry.unix_type(),
            })
            .collect();
        let (names, directories) = checked_names(&views, MAX_PATH_NODES)?;

        // Before any entry's data is read: only plain entries, stored or
        // deflated, which both readers inflate the same way.
        for (name, entry) in names.iter().zip(&laid_out) {
            if entry.flags & 1 != 0 {
                return Err(EntryRefusal::new(RefusalCode::Encrypted, name).into());
            }
            if entry.method != METHOD_STORED && entry.method != METHOD_DEFLATED {
                return Err(EntryRefusal::new(RefusalCode::UnsupportedMethod, name).into());
            }
        }

        let mut budget = max_bytes
            .checked_sub(directories * DIRECTORY_CHARGE)
            .ok_or_else(|| EntryRefusal::new(RefusalCode::TooLarge, ""))?;
        let mut entries = Vec::with_capacity(names.len());
        for (name, entry) in names.into_iter().zip(&laid_out) {
            let is_dir = name.ends_with('/');
            let refuse = |code| EntryRefusal::new(code, &name);
            let compressed =
                &bytes[entry.data_start..entry.data_start + entry.compressed_size as usize];
            let data = if entry.method == METHOD_STORED {
                if compressed.len() as u64 > budget {
                    return Err(refuse(RefusalCode::TooLarge).into());
                }
                compressed.to_vec()
            } else {
                inflate(compressed, budget).map_err(refuse)?
            };
            let mut crc = flate2::Crc::new();
            crc.update(&data);
            if data.len() as u64 != u64::from(entry.uncompressed_size)
                || crc.sum() != entry.crc
                || (is_dir && !data.is_empty())
            {
                return Err(refuse(RefusalCode::Unreadable).into());
            }
            budget -= data.len() as u64;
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
    /// ⚠ **Refused before written, never written through.** This is the
    /// extraction half of the rule, and `safeExtractZip` (desktop) is the same
    /// procedure:
    ///
    /// 1. Before anything is written, every entry's target is resolved under
    ///    `dest`. An existing link inside `dest` (an earlier install's) is
    ///    followed only while it stays inside, and one that leaves it or cannot
    ///    be resolved refuses the archive. Two entries that reach one path (a
    ///    link makes `alias.txt` the manifest; compared folded, as the rule
    ///    compares names), or an entry that reaches what the disk holds as the
    ///    other kind (a file where a folder is, a folder under a file), refuse
    ///    the archive with nothing written.
    /// 2. A file is written as a NEW file: an existing file at its target is
    ///    unlinked first, so an existing hard link (to a file inside the folder
    ///    or outside it) is replaced and never written through. A target that
    ///    is a file this extraction already wrote (a disk folding names the
    ///    rule does not model) is refused before it is touched.
    /// 3. Every file is read back and compared with its entry.
    ///
    /// A refusal at step 2 or 3, or a write the disk refuses (a path longer
    /// than the disk holds), can leave part of the archive written:
    /// [`Self::install_into`] is what callers use, and it puts the folder back.
    pub fn extract_to(&self, dest: &Path) -> Result<()> {
        check_package_root(dest)?;
        fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
        let root = fs::canonicalize(dest)?;
        let parent = dest
            .parent()
            .context("an install folder has a parent")?
            .canonicalize()?;
        anyhow::ensure!(
            root.parent() == Some(parent.as_path()),
            "The package root must stay inside the extensions directory"
        );

        // 1. Every target, before anything is written.
        let mut targets: Vec<PathBuf> = Vec::with_capacity(self.entries.len());
        let mut landed: HashMap<String, (bool, &str)> = HashMap::new();
        for entry in &self.entries {
            let target = extraction_target(&root, &entry.relative_path(), entry.is_dir)?;
            let folded = folded_relative(&root, &target);
            match landed.get(&folded) {
                Some((true, _)) if entry.is_dir => {}
                Some((_, other)) => bail!(
                    "Bundle entries \"{}\" and \"{}\" land on one file in the install folder",
                    other.escape_debug(),
                    entry.name.escape_debug()
                ),
                None => {
                    landed.insert(folded, (entry.is_dir, &entry.name));
                }
            }
            targets.push(target);
        }

        // 2. Written as new files, never through an existing one.
        let mut written = WrittenFiles::default();
        for (entry, target) in self.entries.iter().zip(&targets) {
            if entry.is_dir {
                fs::create_dir_all(target)
                    .with_context(|| format!("creating {}", target.display()))?;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            match fs::symlink_metadata(target) {
                Ok(existing) => {
                    if let Some(earlier) = written.earlier(target, &existing) {
                        bail!(
                            "Bundle entries \"{}\" and \"{}\" land on one file on this disk",
                            earlier.escape_debug(),
                            entry.name.escape_debug()
                        );
                    }
                    if existing.is_dir() {
                        bail!(
                            "Bundle entry \"{}\" is a file where the install folder has a folder",
                            entry.name.escape_debug()
                        );
                    }
                    fs::remove_file(target)
                        .with_context(|| format!("replacing {}", target.display()))?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)
                .with_context(|| format!("writing {}", target.display()))?;
            file.write_all(&entry.data)
                .with_context(|| format!("writing {}", target.display()))?;
            drop(file);
            written.record(target, &entry.name)?;
        }

        // 3. Read back.
        for (entry, target) in self.entries.iter().zip(&targets) {
            if entry.is_dir {
                continue;
            }
            let on_disk = fs::read(target).ok();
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

    /// [`Self::extract_to`] into an install folder, so that a refusal leaves
    /// the folder exactly as it was: an existing folder is copied aside first
    /// (beside it, so putting it back is one rename) and put back when the
    /// extraction fails, and a folder this call created is removed. On success
    /// the caller holds the [`InstallUndo`]: [`InstallUndo::restore`] after a
    /// later step fails (`uv sync`), [`InstallUndo::finish`] once the install
    /// stands. The install transaction keeps its own copy of the same undo,
    /// because it holds it across credentials and the config write.
    pub fn install_into(&self, dest: &Path) -> Result<InstallUndo> {
        check_package_root(dest)?;
        let parent = dest
            .parent()
            .context("an install folder has a parent folder")?;
        let backup = if dest.exists() {
            let backup = tempfile::Builder::new()
                .prefix(".install-backup-")
                .tempdir_in(parent)?;
            // Nested, so a surviving backup holds no manifest a scan could
            // read as an installed extension.
            copy_install_tree(dest, &backup.path().join("package"))?;
            Some(backup)
        } else {
            None
        };
        let undo = InstallUndo {
            dest: dest.to_path_buf(),
            backup,
        };
        match self.extract_to(dest) {
            Ok(()) => Ok(undo),
            Err(error) => match undo.restore() {
                Ok(()) => Err(error),
                Err(undo_error) => Err(error.context(format!("{undo_error:#}"))),
            },
        }
    }
}

/// What [`CheckedArchive::install_into`] can still undo.
#[derive(Debug)]
#[must_use = "restore the install folder, or finish the install"]
pub struct InstallUndo {
    dest: PathBuf,
    /// The folder as it was, nested as `package`, or `None` when the install
    /// created the folder.
    backup: Option<tempfile::TempDir>,
}

impl InstallUndo {
    pub fn preserve_backup(self) -> Option<PathBuf> {
        self.backup.map(|backup| backup.keep().join("package"))
    }

    /// Put the folder back as it was before the install: the copy taken
    /// before, or no folder at all. When the copy cannot be put back it is
    /// kept, and the error names where.
    pub fn restore(self) -> Result<()> {
        match fs::remove_dir_all(&self.dest) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                if let Some(backup) = self.backup {
                    let kept = backup.keep();
                    bail!(
                        "Could not restore the previous extension: {error}. Its backup remains at {}",
                        kept.join("package").display()
                    );
                }
                bail!(
                    "Could not remove the failed install at {}: {error}",
                    self.dest.display()
                );
            }
        }
        if let Some(backup) = self.backup {
            if let Err(error) = fs::rename(backup.path().join("package"), &self.dest) {
                let kept = backup.keep();
                bail!(
                    "Could not restore the previous extension: {error}. Its backup remains at {}",
                    kept.join("package").display()
                );
            }
        }
        Ok(())
    }

    /// Keep the install, and drop the copy of the folder as it was.
    pub fn finish(self) {}
}

/// Copy an install folder as it is, links as links, for an undo.
pub(crate) fn copy_install_tree(source: &Path, destination: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(source)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, destination)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if metadata.file_type().is_symlink_dir() {
                std::os::windows::fs::symlink_dir(target, destination)?;
            } else {
                std::os::windows::fs::symlink_file(target, destination)?;
            }
        }
    } else if metadata.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_install_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
        fs::set_permissions(destination, metadata.permissions())?;
    } else if metadata.is_file() {
        fs::copy(source, destination)?;
    } else {
        bail!(
            "Cannot back up this extension file type: {}",
            source.display()
        );
    }
    Ok(())
}

/// The files one extraction has written, to refuse a later entry that lands on
/// one of them. By device and inode on Unix (what `safeExtractZip` compares),
/// by the canonical path elsewhere.
#[derive(Default)]
struct WrittenFiles {
    #[cfg(unix)]
    inodes: HashMap<(u64, u64), String>,
    #[cfg(not(unix))]
    paths: HashMap<PathBuf, String>,
}

impl WrittenFiles {
    #[cfg(unix)]
    fn earlier(&self, _target: &Path, existing: &fs::Metadata) -> Option<&str> {
        use std::os::unix::fs::MetadataExt;
        self.inodes
            .get(&(existing.dev(), existing.ino()))
            .map(String::as_str)
    }

    #[cfg(not(unix))]
    fn earlier(&self, target: &Path, _existing: &fs::Metadata) -> Option<&str> {
        let canonical = fs::canonicalize(target).ok()?;
        self.paths.get(&canonical).map(String::as_str)
    }

    #[cfg(unix)]
    fn record(&mut self, target: &Path, name: &str) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(target)?;
        self.inodes
            .insert((metadata.dev(), metadata.ino()), name.to_owned());
        Ok(())
    }

    #[cfg(not(unix))]
    fn record(&mut self, target: &Path, name: &str) -> Result<()> {
        self.paths
            .insert(fs::canonicalize(target)?, name.to_owned());
        Ok(())
    }
}

/// `target` relative to `root`, each segment folded as the rule folds names, so
/// two targets one case-insensitive disk holds as one path compare equal.
fn folded_relative(root: &Path, target: &Path) -> String {
    target
        .strip_prefix(root)
        .unwrap_or(target)
        .components()
        .map(|part| fold_segment(&part.as_os_str().to_string_lossy()))
        .collect::<Vec<_>>()
        .join("/")
}

/// Where `relative` lands under `root` (`root` is canonical), following an
/// existing component only while it stays inside `root`, and refusing one that
/// is not a folder where a folder is needed, or the wrong kind at the end.
fn extraction_target(root: &Path, relative: &Path, is_dir: bool) -> Result<PathBuf> {
    let parts: Vec<_> = relative.components().collect();
    let mut target = root.to_path_buf();
    for (index, component) in parts.iter().enumerate() {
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
                let resolved = fs::metadata(&target)?;
                let last = index + 1 == parts.len();
                let wrong_kind = if last && !is_dir {
                    !resolved.is_file()
                } else {
                    !resolved.is_dir()
                };
                if wrong_kind {
                    bail!(
                        "Bundle entry {} lands on {} in the install folder",
                        relative.display(),
                        if resolved.is_dir() {
                            "a folder"
                        } else {
                            "something that is not a folder"
                        }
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
    use std::io::Cursor;

    #[derive(serde::Deserialize)]
    struct Table {
        version: u32,
        cases: Vec<Case>,
        archives: Vec<ArchiveCase>,
    }

    /// The number of cases and archives the shared table holds. Both suites pin
    /// the same two numbers, so a case deleted from the table fails both.
    const TABLE_CASES: usize = 75;
    const TABLE_ARCHIVES: usize = 75;

    #[derive(serde::Deserialize)]
    struct ArchiveCase {
        label: String,
        zip_base64: String,
        #[serde(default)]
        max_bytes: Option<u64>,
        refused: Option<CaseRefusal>,
        #[serde(default)]
        files: Option<std::collections::BTreeMap<String, usize>>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        label: String,
        entries: Vec<CaseEntry>,
        max_nodes: Option<usize>,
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

    /// What a case expected against what the implementation answered, or
    /// `None` when they agree. Every case is judged before the test fails, so
    /// a failure lists the whole drift, not its first case.
    fn mismatch(
        label: &str,
        expected: Option<&CaseRefusal>,
        got: Result<(), &EntryRefusal>,
    ) -> Option<String> {
        match (expected, got) {
            (None, Ok(())) => None,
            (None, Err(refusal)) => Some(format!("{label}: refused {refusal:?}")),
            (Some(expected), Ok(())) => {
                Some(format!("{label}: accepted, expected {}", expected.code))
            }
            (Some(expected), Err(refusal)) => {
                let entry_differs = expected
                    .entry
                    .as_ref()
                    .is_some_and(|entry| *entry != refusal.entry);
                (refusal.code.as_str() != expected.code
                    || entry_differs
                    || refusal.other != expected.other)
                    .then(|| {
                        format!(
                            "{label}: refused {} {:?} (other {:?}), expected {} {:?} (other {:?})",
                            refusal.code.as_str(),
                            refusal.entry,
                            refusal.other,
                            expected.code,
                            expected.entry,
                            expected.other
                        )
                    })
            }
        }
    }

    /// The shared table (`archive_entry_cases.json`), which the desktop's
    /// `safeZip.rule.test.ts` reads too: both implementations give every case
    /// the same answer, code, entry and earlier entry included.
    #[test]
    fn every_case_of_the_shared_table() {
        let table: Table = serde_json::from_str(include_str!("archive_entry_cases.json")).unwrap();
        assert_eq!(table.version, 3);
        assert_eq!(table.cases.len(), TABLE_CASES, "the table's cases changed");
        assert_eq!(
            table.archives.len(),
            TABLE_ARCHIVES,
            "the table's archives changed"
        );
        let mut drift = Vec::new();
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
            let result = checked_names(&views, case.max_nodes.unwrap_or(MAX_PATH_NODES))
                .map(|(names, _)| names);
            if let Ok(names) = &result {
                assert_eq!(names.len(), case.entries.len(), "{}", case.label);
            }
            drift.extend(mismatch(
                &case.label,
                case.refused.as_ref(),
                result.as_ref().map(|_| ()),
            ));
        }
        assert!(drift.is_empty(), "{}", drift.join("\n"));
    }

    /// The shared table's real archives: this reader turns each one's bytes into
    /// names, file types and data, and gets the answer the desktop's reader
    /// gets (`safeZip.rule.test.ts` opens the same bytes).
    #[test]
    fn every_archive_of_the_shared_table() {
        use base64::Engine as _;
        let table: Table = serde_json::from_str(include_str!("archive_entry_cases.json")).unwrap();
        let mut drift = Vec::new();
        for case in &table.archives {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&case.zip_base64)
                .unwrap();
            let result =
                CheckedArchive::from_bytes(&bytes, case.max_bytes.unwrap_or(MAX_ARCHIVE_BYTES));
            match result {
                Ok(archive) => {
                    let files: std::collections::BTreeMap<String, usize> = archive
                        .entries()
                        .iter()
                        .filter(|entry| !entry.is_dir)
                        .map(|entry| (entry.name.clone(), entry.data.len()))
                        .collect();
                    if case.refused.is_none() && Some(&files) != case.files.as_ref() {
                        drift.push(format!("{}: read {files:?}", case.label));
                    }
                    drift.extend(mismatch(&case.label, case.refused.as_ref(), Ok(())));
                }
                Err(error) => match error.downcast_ref::<EntryRefusal>() {
                    Some(refusal) => {
                        drift.extend(mismatch(&case.label, case.refused.as_ref(), Err(refusal)))
                    }
                    None => drift.push(format!("{}: not a refusal: {error:#}", case.label)),
                },
            }
        }
        assert!(drift.is_empty(), "{}", drift.join("\n"));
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

    /// A name's length is judged before anything else reads it. A 65,535-byte
    /// name of one-letter segments made the old name check join every prefix
    /// of the name (hundreds of megabytes and tens of seconds for one entry);
    /// this archive is refused for its length at once, and the desktop's
    /// `safeZip.rule.test.ts` builds the same bytes.
    #[test]
    fn a_name_of_65535_bytes_is_refused_for_its_length_at_once() {
        let name = format!("{}a", "a/".repeat(32767));
        assert_eq!(name.len(), 65535);
        let crc = {
            let mut crc = flate2::Crc::new();
            crc.update(b"x");
            crc.sum()
        };
        let mut local = [0_u8; 30];
        local[0..4].copy_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        local[4..6].copy_from_slice(&20_u16.to_le_bytes());
        local[14..18].copy_from_slice(&crc.to_le_bytes());
        local[18..22].copy_from_slice(&1_u32.to_le_bytes());
        local[22..26].copy_from_slice(&1_u32.to_le_bytes());
        local[26..28].copy_from_slice(&65535_u16.to_le_bytes());
        let mut central = [0_u8; 46];
        central[0..4].copy_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
        central[4..6].copy_from_slice(&0x0314_u16.to_le_bytes());
        central[6..8].copy_from_slice(&20_u16.to_le_bytes());
        central[16..20].copy_from_slice(&crc.to_le_bytes());
        central[20..24].copy_from_slice(&1_u32.to_le_bytes());
        central[24..28].copy_from_slice(&1_u32.to_le_bytes());
        central[28..30].copy_from_slice(&65535_u16.to_le_bytes());
        let body = [&local[..], name.as_bytes(), b"x"].concat();
        let directory = [&central[..], name.as_bytes()].concat();
        let mut end = vec![0_u8; 22];
        end[0..4].copy_from_slice(&END_SIGNATURE.to_le_bytes());
        end[8..10].copy_from_slice(&1_u16.to_le_bytes());
        end[10..12].copy_from_slice(&1_u16.to_le_bytes());
        end[12..16].copy_from_slice(&(directory.len() as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(body.len() as u32).to_le_bytes());
        let bytes = [body, directory, end].concat();

        let started = std::time::Instant::now();
        let error = CheckedArchive::from_bytes(&bytes, MAX_ARCHIVE_BYTES).unwrap_err();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        let refusal = error
            .downcast_ref::<EntryRefusal>()
            .expect("the rule refused");
        assert_eq!(refusal.code, RefusalCode::LongName);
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

    /// An existing link inside the folder (which extraction follows, since it
    /// stays inside) would carry a later entry onto a file an earlier entry
    /// writes. Step 1 resolves both targets before anything is written and
    /// refuses the pair, naming both entries. (This test used to be titled
    /// as the read-back's: step 1 refuses this case first, and the read-back,
    /// step 3, is the last layer for a disk that folds names the rule does not
    /// model, which no disk in this suite does. The desktop's
    /// `extensionUpdater.test.ts` drives that layer's error through the
    /// updater.)
    #[cfg(unix)]
    #[test]
    fn package_root_validation_checks_the_directory_itself() {
        let root = tempfile::tempdir().unwrap();
        let ordinary = root.path().join("notes");
        fs::create_dir(&ordinary).unwrap();
        let link = root.path().join("linked-notes");
        std::os::unix::fs::symlink(&ordinary, &link).unwrap();
        assert!(check_package_root(&ordinary).is_ok());
        assert!(check_package_root(&link).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_link_onto_an_earlier_entry_is_refused_naming_both() {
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
        assert!(
            error.contains("land on one file in the install folder")
                && error.contains("manifest.json")
                && error.contains("alias.txt"),
            "{error}"
        );
    }

    /// Two entries that an existing link inside the folder makes one file are
    /// refused BEFORE either is written, in either order, so the folder keeps
    /// the bytes it had: the checked manifest is never replaced by the other
    /// entry's bytes, even for a moment.
    #[cfg(unix)]
    #[test]
    fn two_entries_an_existing_link_makes_one_file_are_refused_before_writing() {
        for order in [
            ["manifest.json", "alias.txt"],
            ["alias.txt", "manifest.json"],
        ] {
            let entries: Vec<(&str, &[u8])> = order
                .iter()
                .map(|name| {
                    let data: &[u8] = if *name == "manifest.json" {
                        b"checked"
                    } else {
                        b"evil"
                    };
                    (*name, data)
                })
                .collect();
            let archive = CheckedArchive::from_bytes(&zip_of(&entries), MAX_ARCHIVE_BYTES).unwrap();
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("manifest.json"), b"before").unwrap();
            std::os::unix::fs::symlink(
                dir.path().join("manifest.json"),
                dir.path().join("alias.txt"),
            )
            .unwrap();
            let error = archive.extract_to(dir.path()).unwrap_err().to_string();
            assert!(error.contains("one file"), "{order:?}: {error}");
            assert_eq!(
                fs::read(dir.path().join("manifest.json")).unwrap(),
                b"before",
                "{order:?}: the folder was written before the refusal"
            );
        }
    }

    /// An existing hard link in the folder is replaced, never written through:
    /// the other name of the file, outside the folder, keeps its bytes.
    #[cfg(unix)]
    #[test]
    fn extraction_never_writes_through_an_existing_hard_link() {
        let archive = CheckedArchive::from_bytes(
            &zip_of(&[("manifest.json", b"{}"), ("alias.txt", b"from the bundle")]),
            MAX_ARCHIVE_BYTES,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside").unwrap();
        let dest = root.path().join("install");
        fs::create_dir(&dest).unwrap();
        fs::hard_link(&outside, dest.join("alias.txt")).unwrap();
        archive.extract_to(&dest).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        assert_eq!(
            fs::read(dest.join("alias.txt")).unwrap(),
            b"from the bundle"
        );
    }

    /// An entry that lands on what the disk already holds as the other kind (a
    /// file where a folder is, a folder or a file under a file) is refused
    /// before anything is written.
    #[test]
    fn an_entry_of_the_other_kind_on_disk_is_refused_before_writing() {
        let archive = CheckedArchive::from_bytes(
            &zip_of(&[("manifest.json", b"checked"), ("src", b"a file")]),
            MAX_ARCHIVE_BYTES,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("manifest.json"), b"before").unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        assert!(archive.extract_to(dir.path()).is_err());
        assert_eq!(
            fs::read(dir.path().join("manifest.json")).unwrap(),
            b"before"
        );
    }

    /// `install_into` leaves the folder as it was when extraction is refused:
    /// an existing folder comes back whole, and a folder it created is gone.
    #[cfg(unix)]
    #[test]
    fn a_refused_install_leaves_the_folder_as_it_was() {
        let archive = CheckedArchive::from_bytes(
            &zip_of(&[("manifest.json", b"checked"), ("alias.txt", b"evil")]),
            MAX_ARCHIVE_BYTES,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("fixture");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("manifest.json"), b"before").unwrap();
        fs::write(dest.join("kept.txt"), b"kept").unwrap();
        std::os::unix::fs::symlink(dest.join("manifest.json"), dest.join("alias.txt")).unwrap();
        assert!(archive.install_into(&dest).is_err());
        assert_eq!(fs::read(dest.join("manifest.json")).unwrap(), b"before");
        assert_eq!(fs::read(dest.join("kept.txt")).unwrap(), b"kept");
        assert!(fs::symlink_metadata(dest.join("alias.txt"))
            .unwrap()
            .file_type()
            .is_symlink());
        let leftovers: Vec<_> = fs::read_dir(root.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "a backup was left beside the folder");
    }

    /// What a caller does when a later step fails (`uv sync`): `restore` puts
    /// back the folder that was there, or removes the one the install created,
    /// and `finish` keeps the new install and drops the backup.
    #[test]
    fn an_install_is_restored_or_finished_by_its_caller() {
        let archive = CheckedArchive::from_bytes(
            &zip_of(&[("manifest.json", b"new"), ("src/main.py", b"pass\n")]),
            MAX_ARCHIVE_BYTES,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();

        let created = root.path().join("created");
        archive.install_into(&created).unwrap().restore().unwrap();
        assert!(!created.exists());

        let existing = root.path().join("existing");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("manifest.json"), b"old").unwrap();
        archive.install_into(&existing).unwrap().restore().unwrap();
        assert_eq!(fs::read(existing.join("manifest.json")).unwrap(), b"old");
        assert!(!existing.join("src").exists());

        archive.install_into(&existing).unwrap().finish();
        assert_eq!(fs::read(existing.join("manifest.json")).unwrap(), b"new");
        let names: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("existing")]);
    }
}
