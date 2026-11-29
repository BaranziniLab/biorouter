import AdmZip from 'adm-zip';
import fs from 'node:fs';
import path from 'node:path';

/**
 * The one archive entry rule, and the one reader and writer of an extension
 * bundle's archive on the desktop: the file install (`brxt:validate-and-read`
 * and `brxt:install` in `main.ts`) and the extension updater.
 *
 * ⚠ **The rule is stated once, with its cases, in
 * `crates/biorouter/src/extension_install/archive_entry_cases.json`**, and the
 * daemon implements it in `check_entry_names`
 * (`crates/biorouter/src/extension_install/archive.rs`). `safeZip.rule.test.ts`
 * and the Rust tests read that one table, so the two implementations cannot
 * drift: a case one of them answers differently fails its suite. Change the
 * table, this file and the Rust file together.
 *
 * It refuses the WHOLE archive, before any entry is read or written, when any
 * entry's name is not one plain relative path, when an entry records a Unix
 * file type other than a file or a folder (a symbolic link, a device, a pipe, a
 * socket), or when two entries name one path on a case-insensitive disk.
 *
 * ⚠ **The bytes that are checked are the bytes that are written.** A caller used
 * to look `manifest.json` up with `zip.getEntry` (one entry) while the
 * extraction wrote every entry in order. {@link readCheckedZip} reads every
 * entry once into a {@link CheckedZip}; the caller validates from it and
 * {@link safeExtractZip} writes from it, then reads every file back.
 */

/** The most a bundle may expand to, across all its entries. The daemon's `MAX_ARCHIVE_BYTES`. */
export const MAX_BUNDLE_BYTES = 256 * 1024 * 1024;

const S_IFMT = 0o170000;
const S_IFREG = 0o100000;
const S_IFDIR = 0o040000;
/** The zip "version made by" system byte that means Unix. */
const MADE_BY_UNIX = 3;

export type ZipEntryRefusalCode =
  | 'not-utf8'
  | 'empty-name'
  | 'nul'
  | 'control-character'
  | 'backslash'
  | 'absolute'
  | 'colon'
  | 'empty-segment'
  | 'dot-segment'
  | 'dot-dot-segment'
  | 'trailing-dot-or-space'
  | 'reserved-name'
  | 'short-name'
  | 'not-regular'
  | 'duplicate';

const REASONS: Record<ZipEntryRefusalCode, string> = {
  'not-utf8': 'its name is not UTF-8',
  'empty-name': 'its name is empty',
  nul: 'its name contains a NUL character',
  'control-character': 'its name contains a control character',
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
  'not-regular': 'it is a symbolic link, a device, a pipe or a socket, not a file or a folder',
  duplicate: 'it names a path another entry names',
};

/** The rule's refusal: the code the shared table names, the entry, and for a duplicate the earlier entry. */
export class ZipEntryRefusal extends Error {
  constructor(
    readonly code: ZipEntryRefusalCode,
    readonly entry: string,
    readonly other?: string
  ) {
    super(
      code === 'duplicate' && other !== undefined
        ? `Zip entries ${JSON.stringify(other)} and ${JSON.stringify(entry)} name one file on a case-insensitive disk`
        : `Zip entry ${JSON.stringify(entry)} cannot be extracted safely: ${REASONS[code]}`
    );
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
 * One segment of a path as the most forgiving disk Biorouter writes to reads it:
 * NFKC, then case by Unicode rules (upper, then lower, so U+017F is `s` and `ß`
 * is `ss`), then NFKC again. The daemon's `fold_segment` is the same function.
 */
export function foldSegment(segment: string): string {
  return segment.normalize('NFKC').toUpperCase().toLowerCase().normalize('NFKC');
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

/** An 8.3 short name (`MANIFE~1.JSO`). Lengths are code points: the `u` flag. */
function isShortName(segment: string): boolean {
  return /~[0-9]/.test(segment) && /^[^.]{1,8}(\.[^.]{0,3})?$/u.test(segment);
}

/** The checks of the rule that read one entry alone, in the rule's order. */
function shapeRefusal(name: string, unixType: number | null): ZipEntryRefusalCode | undefined {
  if (name === '') return 'empty-name';
  if (name.includes('\0')) return 'nul';
  // eslint-disable-next-line no-control-regex
  if (/[\u0001-\u001f\u007f]/.test(name)) return 'control-character';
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
 * THE rule (the shared table): every entry's name, in archive order, or a
 * {@link ZipEntryRefusal} for the first entry it refuses. A name that ends in
 * `/` is a folder. The names returned are the raw names, which the rule has
 * made canonical: no `.` or `..` segment, no empty segment, no backslash, and no
 * two of them one path on any disk.
 */
export function checkZipEntryNames(entries: readonly RawZipEntryName[]): string[] {
  interface Seen {
    spelling: string;
    folder: boolean;
    explicit: boolean;
    entry: number;
  }
  const names: string[] = [];
  const paths = new Map<string, Seen>();
  entries.forEach((entry, index) => {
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
    const folded = segments.map(foldSegment);
    for (let depth = 1; depth < segments.length; depth++) {
      const key = folded.slice(0, depth).join('/');
      const spelling = segments.slice(0, depth).join('/');
      const seen = paths.get(key);
      if (seen && (!seen.folder || seen.spelling !== spelling)) {
        throw new ZipEntryRefusal('duplicate', name, names[seen.entry]);
      }
      if (!seen) paths.set(key, { spelling, folder: true, explicit: false, entry: index });
    }
    const key = folded.join('/');
    const spelling = segments.join('/');
    const seen = paths.get(key);
    if (seen) {
      if (!isDir || !seen.folder || seen.spelling !== spelling || seen.explicit) {
        throw new ZipEntryRefusal('duplicate', name, names[seen.entry]);
      }
      seen.explicit = true;
    } else {
      paths.set(key, { spelling, folder: isDir, explicit: isDir, entry: index });
    }
    names.push(name);
  });
  return names;
}

/** What an adm-zip entry records, as the rule reads it (the daemon reads the same two fields). */
function rawNameOf(entry: AdmZip.IZipEntry): RawZipEntryName {
  const made = entry.header.made;
  const attr = entry.attr >>> 0;
  const unixType = made >> 8 === MADE_BY_UNIX && attr !== 0 ? (attr >>> 16) & S_IFMT : null;
  return { raw: entry.rawEntryName, unixType };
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

/**
 * Read and check every entry of `zip`, refusing one that expands past
 * `maxBytes`. The rule runs over every entry's name and type before any entry's
 * data is read.
 */
export function readCheckedZip(zip: AdmZip, maxBytes = MAX_BUNDLE_BYTES): CheckedZip {
  const zipEntries = zip.getEntries();
  const names = checkZipEntryNames(zipEntries.map(rawNameOf));
  let budget = maxBytes;
  const entries = names.map((name, index): CheckedZipEntry => {
    const isDirectory = name.endsWith('/');
    if (isDirectory) return { name, isDirectory, data: Buffer.alloc(0) };
    const entry = zipEntries[index];
    if (entry.header.size > budget) {
      throw new Error(`The bundle expands past the ${maxBytes} byte limit`);
    }
    const data = entry.getData();
    if (data.length > budget) {
      throw new Error(`The bundle expands past the ${maxBytes} byte limit`);
    }
    budget -= data.length;
    return { name, isDirectory, data };
  });
  return new CheckedZip(entries);
}

/**
 * Refuse `zip` when the rule refuses any of its entries' names (a
 * {@link ZipEntryRefusal}), without reading their data.
 */
export function assertDistinctZipEntries(zip: AdmZip): void {
  checkZipEntryNames(zip.getEntries().map(rawNameOf));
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

function checkExistingTarget(base: string, target: string): void {
  const physicalBase = fs.realpathSync(base);
  let physicalTarget = physicalBase;
  // Resolve existing components before creating anything. An existing link
  // whose destination cannot be resolved must not fall back to a lexical path.
  for (const part of path.relative(base, target).split(path.sep).filter(Boolean)) {
    physicalTarget = path.join(physicalTarget, part);
    if (fs.lstatSync(physicalTarget, { throwIfNoEntry: false })) {
      physicalTarget = fs.realpathSync(physicalTarget);
    }
    if (physicalTarget !== physicalBase && !physicalTarget.startsWith(physicalBase + path.sep)) {
      throw new Error(`Unsafe zip entry path: ${target}`);
    }
  }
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

/** A checked entry's path under `base`. The rule makes every segment a plain name. */
function checkedTarget(base: string, entry: CheckedZipEntry): string {
  const segments = (entry.isDirectory ? entry.name.slice(0, -1) : entry.name).split('/');
  return path.join(base, ...segments);
}

/**
 * Write every entry of `source` under `destinationDir` from the checked map
 * (an `AdmZip` is read and checked first, so a refused archive writes
 * nothing), then read every file back and throw an
 * {@link ExtractedFileMismatch} when one is not the bytes that were checked.
 *
 * While writing, an existing link inside the folder is followed only while it
 * stays inside, and an entry that would land on a file an earlier entry wrote
 * (an existing hard link or link inside the folder, a disk's own folding) is
 * refused before it overwrites it.
 */
export function safeExtractZip(source: AdmZip | CheckedZip, destinationDir: string): void {
  const checked = source instanceof CheckedZip ? source : readCheckedZip(source);
  const base = path.resolve(destinationDir);
  fs.mkdirSync(base, { recursive: true });

  const written = new Map<string, string>();
  for (const entry of checked.entries) {
    const target = checkedTarget(base, entry);
    checkExistingTarget(base, target);
    if (entry.isDirectory) {
      fs.mkdirSync(target, { recursive: true });
      continue;
    }

    fs.mkdirSync(path.dirname(target), { recursive: true });
    const before = fileIdentity(target);
    const earlier = before === undefined ? undefined : written.get(before);
    if (earlier !== undefined) {
      throw new Error(`Zip entries ${earlier} and ${entry.name} name one file on this disk`);
    }
    fs.writeFileSync(target, entry.data);
    const after = fileIdentity(target);
    if (after !== undefined) written.set(after, entry.name);
  }

  for (const entry of checked.entries) {
    if (entry.isDirectory) continue;
    let onDisk: Buffer | undefined;
    try {
      onDisk = fs.readFileSync(checkedTarget(base, entry));
    } catch {
      onDisk = undefined;
    }
    if (!onDisk || !onDisk.equals(entry.data)) throw new ExtractedFileMismatch(entry.name);
  }
}

/**
 * Whether the file an extraction left at `entryName` holds exactly the bytes of
 * that entry of `source` (for an `AdmZip`, the entry `zip.getEntry` returns).
 * False when either is missing. {@link safeExtractZip} already reads every file
 * back; this answers the question for one file a caller names.
 */
export function extractedFileMatchesEntry(
  source: AdmZip | CheckedZip,
  destinationDir: string,
  entryName: string
): boolean {
  let data: Buffer | undefined;
  if (source instanceof CheckedZip) {
    data = source.file(entryName)?.data;
  } else {
    const entry = source.getEntry(entryName);
    data = entry && !entry.isDirectory ? entry.getData() : undefined;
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
