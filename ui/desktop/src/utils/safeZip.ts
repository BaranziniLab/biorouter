import { sameExtension } from './extensionRenames';
import AdmZip from 'adm-zip';
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import zlib from 'node:zlib';

/**
 * The one archive entry rule, and the one reader and writer of an extension
 * bundle's archive on the desktop: the file install (`brxt:validate-and-read`
 * and `brxt:install` in `main.ts`) and the extension updater.
 *
 * ⚠ **The rule is stated once, with its cases, in
 * `crates/biorouter/src/extension_install/archive_entry_cases.json`**, and the
 * daemon implements it in `check_layout` and `check_entry_names`
 * (`crates/biorouter/src/extension_install/archive.rs`). `safeZip.rule.test.ts`
 * and the Rust tests read that one table, so the two implementations cannot
 * drift: a case one of them answers differently fails its suite. Change the
 * table, this file and the Rust file together.
 *
 * It refuses the WHOLE archive, before any entry is read or written, when the
 * archive's local records do not fill the space before its directory
 * ({@link checkZipLayout}), when any entry's name is not one plain relative
 * ASCII path, when an entry records a Unix file type other than a file or a
 * folder (a symbolic link, a device, a pipe, a socket), or when two entries
 * name one path on a case-insensitive disk.
 *
 * ⚠ **This file parses the archive itself, from its bytes.** adm-zip found the
 * central directory at the offset the archive records, while the daemon's zip
 * library found it by its position, so one file installed two different
 * bundles depending on the installer; adm-zip's entry list also built every
 * folder above every name (`makeTemporaryFolders`), work that grew with the
 * square of a name's segment count. {@link readCheckedZip} takes bytes, checks
 * the layout and the names, and only then reads data, by the same steps as the
 * daemon's `CheckedArchive::from_bytes`. adm-zip stays only to build archives
 * in memory (tests) and to write them.
 *
 * ⚠ **Names are ASCII.** Case folding outside ASCII differs between Unicode
 * versions: Electron 39's Node (ICU 74, Unicode 15.1), the toolchain's Node 24
 * (Unicode 16) and the daemon's Rust (Unicode 17) each folded some letters the
 * others did not, so the desktop accepted pairs the daemon refused. An ASCII
 * name folds by one fixed table ({@link foldSegment}).
 *
 * ⚠ **The bytes that are checked are the bytes that are written.** A caller used
 * to look `manifest.json` up with `zip.getEntry` (one entry) while the
 * extraction wrote every entry in order. {@link readCheckedZip} reads every
 * entry once into a {@link CheckedZip}; the caller validates from it and
 * {@link safeExtractZip} writes from it, then reads every file back.
 *
 * ⚠ **Refused before written, never written through.** {@link safeExtractZip}
 * resolves every entry's target before it writes anything, writes each file as
 * a new file (an existing hard link is replaced, never written through), and a
 * caller that installs uses {@link installCheckedZip}, which puts the folder
 * back when anything fails. `CheckedArchive::extract_to` and `install_into` in
 * `archive.rs` are the same procedure.
 */

/** The most a bundle may expand to, across all its entries: 256 MiB. The daemon's `MAX_ARCHIVE_BYTES`. */
export const MAX_BUNDLE_BYTES = 256 * 1024 * 1024;

const MAX_ENTRIES = 8192;
const MAX_PATH_NODES = 16384;
const DIRECTORY_CHARGE = 4096;
const DATA_DESCRIPTOR = 1 << 3;
const DESCRIPTOR_SIGNATURE = 0x08074b50;

const S_IFMT = 0o170000;
const S_IFREG = 0o100000;
const S_IFDIR = 0o040000;
/** The zip "version made by" systems whose external attributes carry a Unix mode: Unix and OS X. */
const MADE_BY_UNIX = 3;
const MADE_BY_OSX = 19;
/** The longest name, in bytes, the rule reads at all, checked before anything else reads it. */
const MAX_NAME_BYTES = 1024;
/** The longest segment, in bytes, every disk Biorouter writes to holds as one name. */
const MAX_SEGMENT_BYTES = 255;
/** The two compression methods both readers inflate the same way. */
const METHOD_STORED = 0;
const METHOD_DEFLATED = 8;

/** The zip records the layout check reads, and their fixed lengths. */
const END_SIGNATURE = 0x06054b50;
const END_LEN = 22;
const CENTRAL_SIGNATURE = 0x02014b50;
const CENTRAL_LEN = 46;
const LOCAL_SIGNATURE = 0x04034b50;
const LOCAL_LEN = 30;
const ZIP64_LOCATOR_SIGNATURE = 0x07064b50;
const ZIP64_LOCATOR_LEN = 20;
/** Extra field records the layout refuses: zip64 sizes, and an Info-ZIP Unicode path. */
const EXTRA_ZIP64 = 0x0001;
const EXTRA_UNICODE_PATH = 0x7075;

export type ZipEntryRefusalCode =
  // The archive's layout, before any name is read.
  | 'layout'
  | 'structure-limit'
  | 'long-name'
  | 'not-utf8'
  | 'empty-name'
  | 'nul'
  | 'control-character'
  | 'non-ascii'
  | 'backslash'
  | 'absolute'
  | 'colon'
  | 'empty-segment'
  | 'dot-segment'
  | 'dot-dot-segment'
  | 'trailing-dot-or-space'
  | 'reserved-name'
  | 'short-name'
  | 'long-segment'
  | 'not-regular'
  | 'duplicate'
  // The reader's refusals, after the rule over names.
  | 'encrypted'
  | 'unsupported-method'
  | 'too-large'
  | 'unreadable';

const REASONS: Record<ZipEntryRefusalCode, string> = {
  layout: 'the archive has an inconsistent ZIP layout',
  'structure-limit': 'it has too many entries or filesystem paths',
  'long-name': 'its name is longer than 1024 bytes',
  'not-utf8': 'its name is not UTF-8',
  'empty-name': 'its name is empty',
  nul: 'its name contains a NUL character',
  'control-character': 'its name contains a control character',
  'non-ascii': 'its name contains a character outside ASCII',
  backslash: 'its name contains a backslash',
  absolute: 'its name is an absolute path',
  colon: 'its name contains a colon (a drive letter, or a file stream on Windows)',
  'empty-segment': "its name has an empty segment (a doubled '/')",
  'dot-segment': "its name has a '.' segment",
  'dot-dot-segment': "its name has a '..' segment",
  'trailing-dot-or-space': 'a segment of its name ends in a dot or a space, which Windows drops',
  'reserved-name': 'a segment of its name is a Windows device name',
  'short-name':
    'a segment of its name has the shape of an 8.3 short name, which Windows can read as another file',
  'long-segment': 'a segment of its name is longer than 255 bytes',
  'not-regular': 'it is a symbolic link, a device, a pipe or a socket, not a file or a folder',
  duplicate: 'it names a path another entry names',
  encrypted: 'it is encrypted',
  'unsupported-method': 'it is compressed by a method other than stored or deflate',
  'too-large': 'it expands the bundle past its byte limit',
  unreadable:
    'its data does not inflate to its end, is not its declared size, or does not match its checksum',
};

function refusalMessage(
  code: ZipEntryRefusalCode,
  entry: string,
  other: string | undefined,
  detail: string | undefined
): string {
  if (code === 'layout') {
    return `The bundle cannot be installed safely: ${REASONS[code]}${detail ? ` (${detail})` : ''}${entry ? `, at entry ${JSON.stringify(entry)}` : ''}`;
  }
  if (code === 'duplicate' && other !== undefined) {
    return `Zip entries ${JSON.stringify(other)} and ${JSON.stringify(entry)} name one file on a case-insensitive disk`;
  }
  return `Zip entry ${JSON.stringify(entry)} cannot be extracted safely: ${REASONS[code]}`;
}

/**
 * The rule's refusal: the code the shared table names, the entry (empty for a
 * layout refusal of the whole archive), for a duplicate the earlier entry, and
 * for a layout refusal what is wrong.
 */
export class ZipEntryRefusal extends Error {
  constructor(
    readonly code: ZipEntryRefusalCode,
    readonly entry: string,
    readonly other?: string,
    readonly detail?: string
  ) {
    super(refusalMessage(code, entry, other, detail));
    this.name = 'ZipEntryRefusal';
  }
}

/** A file the extraction left that is not the bytes that were checked. */
export class ExtractedFileMismatch extends Error {
  constructor(readonly entry: string) {
    super(
      `The bundle's ${entry} on disk is not the one that was checked, so another of its entries names the same file`
    );
    this.name = 'ExtractedFileMismatch';
  }
}

/** What the rule reads of one entry: its raw name, and the Unix file type its archive records, if any. */
export interface RawZipEntryName {
  raw: Uint8Array;
  /** The mode's file type bits, only when made by Unix with external attributes not 0. */
  unixType: number | null;
}

/**
 * One segment of a path as a case-insensitive disk reads it. The rule admits
 * only ASCII names, so this is ASCII lower case (`A` to `Z` become `a` to `z`,
 * nothing else changes), written out rather than `toLowerCase`, so no runtime's
 * Unicode tables are involved. The daemon's `fold_segment` is the same function.
 */
export function foldSegment(segment: string): string {
  return segment.replace(/[A-Z]/g, (letter) => String.fromCharCode(letter.charCodeAt(0) + 32));
}

const RESERVED_NAMES = new Set([
  'con',
  'prn',
  'aux',
  'nul',
  ...Array.from({ length: 9 }, (_, i) => `com${i + 1}`),
  ...Array.from({ length: 9 }, (_, i) => `lpt${i + 1}`),
  'conin$',
  'conout$',
]);

function isReservedName(segment: string): boolean {
  const stem = foldSegment(segment).split('.')[0].replace(/ +$/, '');
  return RESERVED_NAMES.has(stem);
}

/** An 8.3 short name (`MANIFE~1.JSO`). */
function isShortName(segment: string): boolean {
  return /~[0-9]/.test(segment) && /^[^.]{1,8}(\.[^.]{0,3})?$/.test(segment);
}

/** The checks of the rule that read one entry alone, in the rule's order, after the name's length and encoding. */
function shapeRefusal(name: string, unixType: number | null): ZipEntryRefusalCode | undefined {
  if (name === '') return 'empty-name';
  if (name.includes('\0')) return 'nul';
  // eslint-disable-next-line no-control-regex
  if (/[\u0001-\u001f\u007f]/.test(name)) return 'control-character';
  // eslint-disable-next-line no-control-regex
  if (/[^\u0000-\u007f]/.test(name)) return 'non-ascii';
  if (name.includes('\\')) return 'backslash';
  if (name.startsWith('/')) return 'absolute';
  if (name.includes(':')) return 'colon';
  const body = name.endsWith('/') ? name.slice(0, -1) : name;
  for (const segment of body.split('/')) {
    if (segment === '') return 'empty-segment';
    if (segment === '.') return 'dot-segment';
    if (segment === '..') return 'dot-dot-segment';
    if (segment.endsWith('.') || segment.endsWith(' ')) return 'trailing-dot-or-space';
    if (isReservedName(segment)) return 'reserved-name';
    if (isShortName(segment)) return 'short-name';
    if (segment.length > MAX_SEGMENT_BYTES) return 'long-segment';
  }
  if (unixType !== null) {
    const kind = unixType & S_IFMT;
    if (kind !== 0 && kind !== S_IFREG && kind !== S_IFDIR) return 'not-regular';
  }
  return undefined;
}

const strictUtf8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const lossyUtf8 = new TextDecoder('utf-8', { ignoreBOM: true });

/**
 * THE rule over names (the shared table): every entry's name, in archive
 * order, or a {@link ZipEntryRefusal} for the first entry it refuses. A name
 * that ends in `/` is a folder. The names returned are the raw names, which the
 * rule has made canonical: ASCII, no `.` or `..` segment, no empty segment, no
 * backslash, and no two of them one path on any disk.
 *
 * Linear in the archive's name bytes: every path the archive names is one node,
 * keyed by its parent node and its folded last segment, so no path is rebuilt
 * from its prefix (the daemon's `check_entry_names` is built the same way).
 */
export function checkZipEntryNames(
  entries: readonly RawZipEntryName[],
  maxNodes = MAX_PATH_NODES
): string[] {
  return checkedNames(entries, Math.min(maxNodes, MAX_PATH_NODES)).names;
}

function checkedNames(entries: readonly RawZipEntryName[], maxNodes: number) {
  if (entries.length > MAX_ENTRIES) throw new ZipEntryRefusal('structure-limit', '');
  let directories = 0;
  interface Node {
    spelling: string;
    folder: boolean;
    explicit: boolean;
    entry: number;
  }
  const names: string[] = [];
  const nodes: Node[] = [];
  const children = new Map<string, number>();
  entries.forEach((entry, index) => {
    if (entry.raw.length > MAX_NAME_BYTES) {
      throw new ZipEntryRefusal('long-name', lossyUtf8.decode(entry.raw));
    }
    let name: string;
    try {
      name = strictUtf8.decode(entry.raw);
    } catch {
      throw new ZipEntryRefusal('not-utf8', lossyUtf8.decode(entry.raw));
    }
    const shape = shapeRefusal(name, entry.unixType);
    if (shape) throw new ZipEntryRefusal(shape, name);

    const isDir = name.endsWith('/');
    const segments = (isDir ? name.slice(0, -1) : name).split('/');
    const last = segments.length - 1;
    let parent = -1;
    segments.forEach((segment, depth) => {
      const isLast = depth === last;
      const key = `${parent}/${foldSegment(segment)}`;
      const found = children.get(key);
      if (found !== undefined) {
        const node = nodes[found];
        const clash = isLast
          ? !isDir || !node.folder || node.spelling !== segment || node.explicit
          : !node.folder || node.spelling !== segment;
        if (clash) throw new ZipEntryRefusal('duplicate', name, names[node.entry]);
        if (isLast) node.explicit = true;
        parent = found;
      } else {
        if (nodes.length >= maxNodes) throw new ZipEntryRefusal('structure-limit', name);
        if (!isLast || isDir) directories++;
        nodes.push({
          spelling: segment,
          folder: !isLast || isDir,
          explicit: isLast && isDir,
          entry: index,
        });
        parent = nodes.length - 1;
        children.set(key, parent);
      }
    });
    names.push(name);
  });
  return { names, directories };
}

/** One entry as the archive's layout records it: what its central header says, and where its data starts. */
export interface ZipLayoutEntry {
  readonly centralOffset: number;
  readonly name: Buffer;
  /** The high byte of "version made by". */
  readonly system: number;
  readonly flags: number;
  readonly method: number;
  readonly crc: number;
  readonly compressedSize: number;
  readonly uncompressedSize: number;
  readonly externalAttributes: number;
  readonly localOffset: number;
  dataStart: number;
}

function unixTypeOf(entry: ZipLayoutEntry): number | null {
  return (entry.system === MADE_BY_UNIX || entry.system === MADE_BY_OSX) &&
    entry.externalAttributes !== 0
    ? (entry.externalAttributes >>> 16) & S_IFMT
    : null;
}

/**
 * The records of one extra field, judged: each record fits inside the field
 * and consumes it completely, and none is zip64 or an Info-ZIP
 * Unicode path.
 */
function extraFieldRefusal(extra: Buffer): string | undefined {
  let at = 0;
  while (extra.length - at >= 4) {
    const id = extra.readUInt16LE(at);
    const size = extra.readUInt16LE(at + 2);
    if (at + 4 + size > extra.length) return 'an extra field record runs past its extra field';
    if (id === EXTRA_ZIP64) return 'an entry carries zip64 sizes';
    if (id === EXTRA_UNICODE_PATH) {
      return 'an entry carries an Info-ZIP Unicode path, which some readers use in place of its name';
    }
    at += 4 + size;
  }
  return at === extra.length ? undefined : 'an extra field has an incomplete record header';
}

function layoutRefusal(name: Buffer | undefined, detail: string): ZipEntryRefusal {
  return new ZipEntryRefusal('layout', name ? lossyUtf8.decode(name) : '', undefined, detail);
}

/** The whole archive's layout refusal, which names no entry. */
function wholeLayout(detail: string): ZipEntryRefusal {
  return layoutRefusal(undefined, detail);
}

/**
 * THE layout check (the first line of the shared table's rule), over the
 * archive's bytes before any entry data is read. The daemon checks the same
 * end record, central directory, local headers and boundaries between records.
 */
export function checkZipLayout(bytes: Buffer): ZipLayoutEntry[] {
  const { end, total, directoryOffset } = endRecord(bytes);
  if (total > MAX_ENTRIES) throw new ZipEntryRefusal('structure-limit', '');
  const entries = centralHeaders(bytes, end, total, directoryOffset);
  checkLocalHeaders(bytes, directoryOffset, entries);
  checkRecordBoundaries(bytes, directoryOffset, entries);
  return entries;
}

/**
 * The layout's end record: its position, its entry count and the central
 * directory's offset, once it is the record nearest the end (as every reader
 * that scans from the end finds it), its comment ends the file exactly, the
 * archive is not zip64 and is on one disk, and the central directory ends
 * exactly where the record starts.
 */
function endRecord(bytes: Buffer): { end: number; total: number; directoryOffset: number } {
  if (bytes.length < END_LEN) throw wholeLayout('it is too short to be a zip archive');
  const last = bytes.length - END_LEN;
  const lowest = Math.max(0, last - 0xffff);
  let end = -1;
  for (let at = last; at >= lowest; at--) {
    if (bytes.readUInt32LE(at) === END_SIGNATURE) {
      end = at;
      break;
    }
  }
  if (end < 0) throw wholeLayout('it has no end of central directory record');
  if (end + END_LEN + bytes.readUInt16LE(end + 20) !== bytes.length) {
    throw wholeLayout('bytes follow its end of central directory record');
  }
  const disk = bytes.readUInt16LE(end + 4);
  const directoryDisk = bytes.readUInt16LE(end + 6);
  const onThisDisk = bytes.readUInt16LE(end + 8);
  const total = bytes.readUInt16LE(end + 10);
  const directorySize = bytes.readUInt32LE(end + 12);
  const directoryOffset = bytes.readUInt32LE(end + 16);
  const zip64Locator =
    end >= ZIP64_LOCATOR_LEN &&
    bytes.readUInt32LE(end - ZIP64_LOCATOR_LEN) === ZIP64_LOCATOR_SIGNATURE;
  if (
    zip64Locator ||
    total === 0xffff ||
    onThisDisk === 0xffff ||
    directorySize === 0xffffffff ||
    directoryOffset === 0xffffffff
  ) {
    throw wholeLayout('it is a zip64 archive');
  }
  if (disk !== 0 || directoryDisk !== 0 || onThisDisk !== total) {
    throw wholeLayout('it spans more than one disk');
  }
  if (directoryOffset + directorySize !== end) {
    throw wholeLayout(
      'its central directory does not end where its end record starts (bytes before the archive, or a second central directory)'
    );
  }
  return { end, total, directoryOffset };
}

/**
 * The layout's central directory, from `directoryOffset` to `end`: `total`
 * headers that fill it exactly, none zip64 or on another disk, and none whose
 * extra field fails {@link extraFieldRefusal}.
 */
function centralHeaders(
  bytes: Buffer,
  end: number,
  total: number,
  directoryOffset: number
): ZipLayoutEntry[] {
  const entries: ZipLayoutEntry[] = [];
  let at = directoryOffset;
  for (let index = 0; index < total; index++) {
    if (at + CENTRAL_LEN > end || bytes.readUInt32LE(at) !== CENTRAL_SIGNATURE) {
      throw wholeLayout('its central directory holds fewer headers than its end record counts');
    }
    const nameLen = bytes.readUInt16LE(at + 28);
    const extraLen = bytes.readUInt16LE(at + 30);
    const commentLen = bytes.readUInt16LE(at + 32);
    const headerEnd = at + CENTRAL_LEN + nameLen + extraLen + commentLen;
    if (headerEnd > end) {
      throw wholeLayout('a central directory header runs past the central directory');
    }
    const name = bytes.subarray(at + CENTRAL_LEN, at + CENTRAL_LEN + nameLen);
    const extra = bytes.subarray(at + CENTRAL_LEN + nameLen, at + CENTRAL_LEN + nameLen + extraLen);
    const entry: ZipLayoutEntry = {
      centralOffset: at,
      name,
      system: bytes[at + 5],
      flags: bytes.readUInt16LE(at + 8),
      method: bytes.readUInt16LE(at + 10),
      crc: bytes.readUInt32LE(at + 16),
      compressedSize: bytes.readUInt32LE(at + 20),
      uncompressedSize: bytes.readUInt32LE(at + 24),
      externalAttributes: bytes.readUInt32LE(at + 38),
      localOffset: bytes.readUInt32LE(at + 42),
      dataStart: 0,
    };
    const diskStart = bytes.readUInt16LE(at + 34);
    if (
      entry.compressedSize === 0xffffffff ||
      entry.uncompressedSize === 0xffffffff ||
      entry.localOffset === 0xffffffff ||
      diskStart === 0xffff
    ) {
      throw layoutRefusal(name, 'an entry is zip64');
    }
    if (diskStart !== 0) throw layoutRefusal(name, 'an entry is on another disk');
    const extraProblem = extraFieldRefusal(extra);
    if (extraProblem) throw layoutRefusal(name, extraProblem);
    entries.push(entry);
    at = headerEnd;
  }
  if (at !== end) throw wholeLayout('its central directory holds more than its end record counts');
  return entries;
}

/**
 * The layout's local headers: each entry's lies before the central directory,
 * names the same bytes and records the same method as its central header, has
 * an extra field that passes {@link extraFieldRefusal}, and its data ends
 * before the central directory. Sets each entry's `dataStart`.
 */
function checkLocalHeaders(
  bytes: Buffer,
  directoryOffset: number,
  entries: ZipLayoutEntry[]
): void {
  for (const entry of entries) {
    const local = entry.localOffset;
    if (local + LOCAL_LEN > directoryOffset || bytes.readUInt32LE(local) !== LOCAL_SIGNATURE) {
      throw layoutRefusal(entry.name, "an entry's local header is missing");
    }
    const localNameLen = bytes.readUInt16LE(local + 26);
    const localExtraLen = bytes.readUInt16LE(local + 28);
    const dataStart = local + LOCAL_LEN + localNameLen + localExtraLen;
    if (dataStart > directoryOffset) {
      throw layoutRefusal(entry.name, "an entry's local header runs into the central directory");
    }
    if (!bytes.subarray(local + LOCAL_LEN, local + LOCAL_LEN + localNameLen).equals(entry.name)) {
      throw layoutRefusal(entry.name, "an entry's local header names another file");
    }
    if (bytes.readUInt16LE(local + 8) !== entry.method) {
      throw layoutRefusal(entry.name, "an entry's local header records another compression method");
    }
    const central = entry.centralOffset;
    const descriptor = (entry.flags & DATA_DESCRIPTOR) !== 0;
    const localValues = [
      [14, entry.crc],
      [18, entry.compressedSize],
      [22, entry.uncompressedSize],
    ];
    if (
      !bytes.subarray(local + 4, local + 14).equals(bytes.subarray(central + 6, central + 16)) ||
      localValues.some(([at, expected]) => {
        const value = bytes.readUInt32LE(local + at);
        return value !== expected && !(descriptor && value === 0);
      })
    ) {
      throw layoutRefusal(entry.name, 'the local and central header fields disagree');
    }
    const localProblem = extraFieldRefusal(
      bytes.subarray(local + LOCAL_LEN + localNameLen, dataStart)
    );
    if (localProblem) throw layoutRefusal(entry.name, localProblem);
    if (dataStart + entry.compressedSize > directoryOffset) {
      throw layoutRefusal(entry.name, "an entry's data runs into the central directory");
    }
    entry.dataStart = dataStart;
  }
}

/** Local records, in physical order, must fill the entire space before the central directory. */
function checkRecordBoundaries(
  bytes: Buffer,
  directoryOffset: number,
  entries: ZipLayoutEntry[]
): void {
  const physical = [...entries].sort((a, b) => a.localOffset - b.localOffset);
  if ((physical[0]?.localOffset ?? directoryOffset) !== 0) {
    throw wholeLayout('the first local record does not start at offset zero');
  }
  physical.forEach((entry, index) => {
    const end = physical[index + 1]?.localOffset ?? directoryOffset;
    const dataEnd = entry.dataStart + entry.compressedSize;
    if ((entry.flags & DATA_DESCRIPTOR) === 0) {
      if (dataEnd !== end) throw layoutRefusal(entry.name, 'the local records are not contiguous');
      return;
    }
    const length = end - dataEnd;
    let descriptor = dataEnd;
    if (length === 16 && bytes.readUInt32LE(dataEnd) === DESCRIPTOR_SIGNATURE) descriptor += 4;
    else if (length !== 12)
      throw layoutRefusal(entry.name, 'an entry has an invalid data descriptor');
    if (
      bytes.readUInt32LE(descriptor) !== entry.crc ||
      bytes.readUInt32LE(descriptor + 4) !== entry.compressedSize ||
      bytes.readUInt32LE(descriptor + 8) !== entry.uncompressedSize
    ) {
      throw layoutRefusal(
        entry.name,
        "an entry's data descriptor disagrees with its central header"
      );
    }
  });
}

/** One entry of a {@link CheckedZip}: its checked name (a folder's ends in `/`), and a file's bytes. */
export interface CheckedZipEntry {
  readonly name: string;
  readonly isDirectory: boolean;
  readonly data: Buffer;
}

/** An archive read once and checked by the rule, with every entry's bytes in memory. */
export class CheckedZip {
  constructor(readonly entries: readonly CheckedZipEntry[]) {}

  /** The entry named exactly `name`. Under the rule there is at most one, and it lands at that path. */
  get(name: string): CheckedZipEntry | undefined {
    return this.entries.find((entry) => entry.name === name);
  }

  /** The FILE named exactly `name`. */
  file(name: string): CheckedZipEntry | undefined {
    const entry = this.get(name);
    return entry && !entry.isDirectory ? entry : undefined;
  }
}

/** A CRC-32, from zlib (Node 22.2 and later: Electron 39's Node and the toolchain's Node 24). */
function crc32(data: Buffer): number {
  const fromZlib = (zlib as { crc32?: (data: Buffer) => number }).crc32;
  if (!fromZlib) throw new Error('This runtime cannot check a bundle entry checksum');
  return fromZlib(data) >>> 0;
}

/**
 * One file entry's bytes, read from its compressed size and measured while
 * inflating, never taken from the size it declares: past `budget` is
 * `too-large`. A deflate stream must reach its end within the entry's bytes
 * and use all its compressed bytes, a stored
 * entry's two sizes must agree, the data must be the declared size, and it
 * must match the central header's CRC-32, or it is `unreadable`, as the
 * daemon's reader judges it.
 */
function entryData(bytes: Buffer, entry: ZipLayoutEntry, name: string, budget: number): Buffer {
  const compressed = bytes.subarray(entry.dataStart, entry.dataStart + entry.compressedSize);
  let data: Buffer;
  if (entry.method === METHOD_STORED) {
    if (compressed.length > budget) throw new ZipEntryRefusal('too-large', name);
    if (entry.compressedSize !== entry.uncompressedSize) {
      throw new ZipEntryRefusal('unreadable', name);
    }
    data = Buffer.from(compressed);
  } else {
    try {
      // Node returns the engine with info:true. Its input counter also exposes trailing data.
      const result = zlib.inflateRawSync(compressed, {
        info: true,
        maxOutputLength: budget + 1,
      }) as unknown as { buffer: Buffer; engine: zlib.InflateRaw };
      if (result.engine.bytesWritten !== compressed.length)
        throw new ZipEntryRefusal('unreadable', name);
      data = result.buffer;
    } catch (err) {
      if ((err as { code?: string }).code === 'ERR_BUFFER_TOO_LARGE') {
        throw new ZipEntryRefusal('too-large', name);
      }
      throw new ZipEntryRefusal('unreadable', name);
    }
    if (data.length > budget) throw new ZipEntryRefusal('too-large', name);
    if (data.length !== entry.uncompressedSize) throw new ZipEntryRefusal('unreadable', name);
  }
  if (crc32(data) !== entry.crc >>> 0) throw new ZipEntryRefusal('unreadable', name);
  return data;
}

/**
 * The bytes of `source`: an archive's own bytes, or the bytes of one adm-zip
 * built in memory (tests). adm-zip's constructor returns a plain object, so it
 * is told apart by its methods, not by `instanceof`.
 */
function bytesOf(source: AdmZip | Uint8Array): Buffer {
  if (!(source instanceof Uint8Array) && typeof source.toBuffer === 'function') {
    return source.toBuffer();
  }
  const view = source as Uint8Array;
  return Buffer.from(view.buffer, view.byteOffset, view.byteLength);
}

/** The rule's view of every entry of a laid-out archive. */
function rawNames(entries: readonly ZipLayoutEntry[]): RawZipEntryName[] {
  return entries.map((entry) => ({ raw: entry.name, unixType: unixTypeOf(entry) }));
}

/**
 * Read and check the archive `source` (its bytes), refusing one that expands
 * past `maxBytes`. The layout is checked over the bytes, the rule runs over
 * every entry's name and type, and the reader refuses an encrypted entry or one
 * compressed by a method other than stored or deflate, all before any entry's
 * data is read (the shared table's `rule`). An `AdmZip` is accepted for an
 * archive built in memory, and read through the bytes it writes.
 */
export function readCheckedZip(
  source: AdmZip | Uint8Array,
  maxBytes = MAX_BUNDLE_BYTES
): CheckedZip {
  const bytes = bytesOf(source);
  const laidOut = checkZipLayout(bytes);
  const { names, directories } = checkedNames(rawNames(laidOut), MAX_PATH_NODES);
  names.forEach((name, index) => {
    const entry = laidOut[index];
    if ((entry.flags & 1) !== 0) throw new ZipEntryRefusal('encrypted', name);
    if (entry.method !== METHOD_STORED && entry.method !== METHOD_DEFLATED) {
      throw new ZipEntryRefusal('unsupported-method', name);
    }
  });
  let budget = maxBytes - directories * DIRECTORY_CHARGE;
  if (budget < 0) throw new ZipEntryRefusal('too-large', '');
  const entries = names.map((name, index): CheckedZipEntry => {
    const isDirectory = name.endsWith('/');
    const data = entryData(bytes, laidOut[index], name, budget);
    if (isDirectory && data.length) throw new ZipEntryRefusal('unreadable', name);
    budget -= data.length;
    return { name, isDirectory, data };
  });
  return new CheckedZip(entries);
}

/**
 * Read and check the bundle file at `filePath`: refused above
 * {@link MAX_BUNDLE_BYTES} before it is read, as the daemon's
 * `CheckedArchive::read` refuses it, then read once by {@link readCheckedZip}.
 */
export function readCheckedZipFile(filePath: string): CheckedZip {
  return readCheckedZip(readBoundedFile(filePath, MAX_BUNDLE_BYTES, 'bundle'));
}

/** One opened descriptor supplies both the size and all bytes. */
export function readBoundedFile(
  filePath: string,
  limit: number,
  description: string,
  rejectLinks = false
): Buffer {
  const flags =
    fs.constants.O_RDONLY |
    (fs.constants.O_NONBLOCK ?? 0) |
    (rejectLinks ? (fs.constants.O_NOFOLLOW ?? 0) : 0);
  const fd = fs.openSync(filePath, flags);
  try {
    const file = fs.fstatSync(fd);
    if (!file.isFile()) throw new Error(`The ${description} must be a regular file.`);
    if (file.size > limit) throw new Error(`The ${description} is larger than ${limit} bytes`);
    const bytes = Buffer.alloc(file.size);
    let offset = 0;
    while (offset < bytes.length) {
      const count = fs.readSync(fd, bytes, offset, bytes.length - offset, null);
      if (count === 0) throw new Error(`The ${description} changed while it was read.`);
      offset += count;
    }
    if (fs.readSync(fd, Buffer.alloc(1), 0, 1, null))
      throw new Error(`The ${description} changed while it was read.`);
    return bytes;
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * Refuse `source` when its layout or the rule refuses it (a
 * {@link ZipEntryRefusal}), without reading any entry's data.
 */
export function assertDistinctZipEntries(source: AdmZip | Uint8Array): void {
  checkZipEntryNames(rawNames(checkZipLayout(bytesOf(source))));
}

function safeEntryName(entryName: string): string {
  if (!entryName || entryName.includes('\0')) {
    throw new Error(`Unsafe zip entry path: ${entryName}`);
  }
  if (path.isAbsolute(entryName) || path.win32.isAbsolute(entryName)) {
    throw new Error(`Unsafe zip entry path: ${entryName}`);
  }
  const parts = entryName.split(/[\\/]+/).filter((part) => part && part !== '.');
  if (parts.some((part) => part === '..')) {
    throw new Error(`Unsafe zip entry path: ${entryName}`);
  }
  return parts.join(path.sep);
}

/**
 * Where a relative archive path lands under `baseDir`, refusing one that leaves
 * it. A path guard for archives that are not extension bundles (an exported
 * application, `appExport.ts`); an extension bundle goes through
 * {@link readCheckedZip}, whose rule is stricter.
 */
export function safeZipEntryTarget(baseDir: string, entryName: string): string {
  const relativeName = safeEntryName(entryName);
  const base = path.resolve(baseDir);
  const resolved = path.resolve(base, relativeName);
  if (resolved !== base && !resolved.startsWith(base + path.sep)) {
    throw new Error(`Unsafe zip entry path: ${entryName}`);
  }
  return resolved;
}

/**
 * Where a checked entry lands under `physicalBase` (the folder's real path),
 * following an existing component only while it stays inside, and refusing an
 * existing component that is not a folder where a folder is needed, or the
 * wrong kind at the end. A link whose destination cannot be resolved is
 * refused, never followed lexically.
 */
function resolvedTarget(physicalBase: string, entry: CheckedZipEntry): string {
  const segments = (entry.isDirectory ? entry.name.slice(0, -1) : entry.name).split('/');
  let target = physicalBase;
  segments.forEach((segment, index) => {
    target = path.join(target, segment);
    if (!fs.lstatSync(target, { throwIfNoEntry: false })) return;
    target = fs.realpathSync(target);
    if (target !== physicalBase && !target.startsWith(physicalBase + path.sep)) {
      throw new Error(`Unsafe zip entry path: ${entry.name}`);
    }
    const resolved = fs.statSync(target);
    const last = index === segments.length - 1;
    const wrongKind = last && !entry.isDirectory ? !resolved.isFile() : !resolved.isDirectory();
    if (wrongKind) {
      throw new Error(
        `Bundle entry ${JSON.stringify(entry.name)} lands on ${resolved.isDirectory() ? 'a folder' : 'something that is not a folder'} in the install folder`
      );
    }
  });
  return target;
}

/** `target` relative to `physicalBase`, each segment folded as the rule folds names. */
function foldedRelative(physicalBase: string, target: string): string {
  return path
    .relative(physicalBase, target)
    .split(path.sep)
    .filter(Boolean)
    .map(foldSegment)
    .join('/');
}

/**
 * The file a path reaches (through links), as its device and inode, or
 * `undefined` when there is none or the disk reports no inode (0).
 */
function fileIdentity(target: string): string | undefined {
  const stat = fs.statSync(target, { bigint: true, throwIfNoEntry: false });
  if (!stat || stat.ino === 0n) return undefined;
  return `${stat.dev}:${stat.ino}`;
}

/**
 * Write every entry of `source` under `destinationDir` from the checked map
 * (an `AdmZip` is read and checked first, so a refused archive writes
 * nothing), then read every file back and throw an
 * {@link ExtractedFileMismatch} when one is not the bytes that were checked.
 *
 * 1. Before anything is written, every entry's target is resolved: an existing
 *    link inside the folder is followed only while it stays inside, and two
 *    entries that reach one path (compared folded, as the rule compares names),
 *    or an entry that reaches what the disk holds as the other kind, refuse the
 *    archive with nothing written.
 * 2. Each file is written as a NEW file: an existing file at its target is
 *    unlinked first, so an existing hard link is replaced and never written
 *    through, and a target that is a file this extraction already wrote (a disk
 *    folding names the rule does not model) is refused before it is touched.
 * 3. Every file is read back.
 *
 * A refusal at step 2 or 3, or a write the disk refuses, can leave part of the
 * archive written: an installer calls {@link installCheckedZip}, which puts
 * the folder back.
 */
export function checkInstalledPackageIdentity(dir: string, expected: string): void {
  checkPackageRoot(dir);
  const manifestPath = path.join(dir, 'manifest.json');
  const file = fs.lstatSync(manifestPath, { throwIfNoEntry: false });
  if (!file) return;
  if (!file.isFile() || file.size > 1024 * 1024)
    throw new Error('The installed package manifest cannot be verified.');
  const manifest = JSON.parse(
    readBoundedFile(manifestPath, 1024 * 1024, 'installed manifest', true).toString('utf8')
  ) as { name?: unknown };
  if (typeof manifest.name !== 'string' || !sameExtension(expected, manifest.name))
    throw new Error('A different package occupies this install directory.');
}

export function checkPackageRoot(directory: string): void {
  const entry = fs.lstatSync(directory, { throwIfNoEntry: false });
  if (entry && (!entry.isDirectory() || entry.isSymbolicLink())) {
    throw new Error('The package root must be a directory and cannot be a link.');
  }
}

export function safeExtractZip(source: AdmZip | CheckedZip, destinationDir: string): void {
  const checked = source instanceof CheckedZip ? source : readCheckedZip(source);
  const base = path.resolve(destinationDir);
  checkPackageRoot(base);
  fs.mkdirSync(base, { recursive: true });
  const physicalBase = fs.realpathSync(base);
  if (path.dirname(physicalBase) !== fs.realpathSync(path.dirname(base))) {
    throw new Error('The package root must stay inside the extensions directory.');
  }

  const landed = new Map<string, CheckedZipEntry>();
  const targets = checked.entries.map((entry) => {
    const target = resolvedTarget(physicalBase, entry);
    const key = foldedRelative(physicalBase, target);
    const earlier = landed.get(key);
    if (earlier && !(earlier.isDirectory && entry.isDirectory)) {
      throw new Error(
        `Bundle entries ${JSON.stringify(earlier.name)} and ${JSON.stringify(entry.name)} land on one file in the install folder`
      );
    }
    if (!earlier) landed.set(key, entry);
    return target;
  });

  const written = new Map<string, string>();
  checked.entries.forEach((entry, index) => {
    const target = targets[index];
    if (entry.isDirectory) {
      fs.mkdirSync(target, { recursive: true });
      return;
    }
    fs.mkdirSync(path.dirname(target), { recursive: true });
    const existing = fs.lstatSync(target, { throwIfNoEntry: false });
    if (existing) {
      const identity = fileIdentity(target);
      const earlier = identity === undefined ? undefined : written.get(identity);
      if (earlier !== undefined) {
        throw new Error(
          `Bundle entries ${JSON.stringify(earlier)} and ${JSON.stringify(entry.name)} land on one file on this disk`
        );
      }
      if (existing.isDirectory()) {
        throw new Error(
          `Bundle entry ${JSON.stringify(entry.name)} is a file where the install folder has a folder`
        );
      }
      fs.unlinkSync(target);
    }
    fs.writeFileSync(target, entry.data, { flag: 'wx' });
    const after = fileIdentity(target);
    if (after !== undefined) written.set(after, entry.name);
  });

  checked.entries.forEach((entry, index) => {
    if (entry.isDirectory) return;
    let onDisk: Buffer | undefined;
    try {
      onDisk = fs.readFileSync(targets[index]);
    } catch {
      onDisk = undefined;
    }
    if (!onDisk || !onDisk.equals(entry.data)) throw new ExtractedFileMismatch(entry.name);
  });
}

/** What {@link installCheckedZip} can still undo. */
export interface InstallUndo {
  /** Put the folder back as it was before the install: the copy taken before, or no folder. */
  restore(): Promise<void>;
  /** Keep the install, and drop the copy of the folder as it was. */
  finish(): Promise<void>;
}

/**
 * {@link safeExtractZip} into an install folder, so that a refusal leaves the
 * folder exactly as it was: an existing folder is copied aside first (beside it,
 * links as links, so putting it back is one rename) and put back when the
 * extraction fails, and a folder this call created is removed. On success the
 * caller holds the {@link InstallUndo}: `restore()` after a later step fails
 * (`uv sync`), `finish()` once the install stands. The daemon's
 * `CheckedArchive::install_into` is the same procedure.
 */
export async function installCheckedZip(
  checked: CheckedZip,
  installDir: string,
  checkLease?: () => void
): Promise<InstallUndo> {
  checkPackageRoot(installDir);
  let backupRoot: string | undefined;
  let backupDir: string | undefined;
  if (fs.existsSync(installDir)) {
    // Nested, so a surviving backup holds no manifest a scan could read as an
    // installed extension. The `.install-backup-` prefix is the daemon's.
    backupRoot = await fsp.mkdtemp(path.join(path.dirname(installDir), '.install-backup-'));
    backupDir = path.join(backupRoot, 'package');
    await fsp.cp(installDir, backupDir, { recursive: true, verbatimSymlinks: true });
  }
  const drop = async () => {
    if (backupRoot) await fsp.rm(backupRoot, { recursive: true, force: true });
  };
  const undo: InstallUndo = {
    async restore() {
      checkLease?.();
      await fsp.rm(installDir, { recursive: true, force: true });
      if (backupDir) {
        try {
          await fsp.rename(backupDir, installDir);
        } catch (err) {
          throw new Error(
            `Could not restore the previous extension: ${(err as Error).message}. Its backup remains at ${backupDir}`
          );
        }
      }
      await drop();
    },
    async finish() {
      checkLease?.();
      await drop().catch(() => {
        /* best effort: a leftover backup holds no manifest a scan reads */
      });
    },
  };
  try {
    checkLease?.();
    safeExtractZip(checked, installDir);
  } catch (err) {
    try {
      await undo.restore();
    } catch (undoError) {
      throw new Error(`${(err as Error).message}; ${(undoError as Error).message}`);
    }
    throw err;
  }
  return undo;
}

/**
 * Whether the file an extraction left at `entryName` holds exactly the bytes of
 * that entry of `source` (an `AdmZip` is read through {@link readCheckedZip}).
 * False when either is missing, or the archive is refused. {@link safeExtractZip} already reads every file
 * back; this answers the question for one file a caller names.
 */
export function extractedFileMatchesEntry(
  source: AdmZip | CheckedZip,
  destinationDir: string,
  entryName: string
): boolean {
  let data: Buffer | undefined;
  try {
    data = (source instanceof CheckedZip ? source : readCheckedZip(source)).file(entryName)?.data;
  } catch {
    data = undefined;
  }
  if (!data) return false;
  let onDisk: Buffer;
  try {
    onDisk = fs.readFileSync(safeZipEntryTarget(destinationDir, entryName));
  } catch {
    return false;
  }
  return onDisk.equals(data);
}
