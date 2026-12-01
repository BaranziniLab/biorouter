// @vitest-environment node

/**
 * The one archive entry rule, pinned to the daemon's implementation by one
 * table: `crates/biorouter/src/extension_install/archive_entry_cases.json`,
 * which `every_case_of_the_shared_table` in
 * `crates/biorouter/src/extension_install/archive.rs` reads too. Every case
 * must get the same answer here as there (accepted, or refused with the same
 * code, entry and earlier entry), so the desktop and the daemon cannot drift.
 */
import { describe, expect, it } from 'vitest';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import AdmZip from 'adm-zip';
import zlib from 'node:zlib';
import {
  checkZipEntryNames,
  safeExtractZip,
  MAX_BUNDLE_BYTES,
  readCheckedZip,
  readCheckedZipFile,
  ZipEntryRefusal,
  type RawZipEntryName,
} from './safeZip';

// adm-zip reads an archive's bytes only under Node's own `Uint8Array`, so the
// reader's tests run in the node environment this file declares (a jsdom
// environment hands adm-zip another realm's typed arrays, and it reads nothing).
function tempDir(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'biorouter-safe-zip-rule-'));
}

const TABLE = new URL(
  '../../../../crates/biorouter/src/extension_install/archive_entry_cases.json',
  import.meta.url
);

interface CaseEntry {
  name?: string;
  name_hex?: string;
  type?: string;
}

interface Case {
  label: string;
  entries: CaseEntry[];
  max_nodes?: number;
  refused: { code: string; entry?: string; other?: string } | null;
}

interface ArchiveCase {
  label: string;
  zip_base64: string;
  max_bytes?: number;
  refused: { code: string; entry?: string; other?: string } | null;
  files?: Record<string, number>;
}

/**
 * The number of cases and archives the shared table holds. The daemon's suite
 * pins the same two numbers, so a case deleted from the table fails both.
 */
const TABLE_CASES = 75;
const TABLE_ARCHIVES = 75;

const UNIX_TYPES: Record<string, number> = {
  file: 0o100000,
  directory: 0o040000,
  symlink: 0o120000,
  fifo: 0o010000,
  'char-device': 0o020000,
  'block-device': 0o060000,
  socket: 0o140000,
};

function rawOf(entry: CaseEntry): RawZipEntryName {
  const raw =
    entry.name !== undefined
      ? Buffer.from(entry.name, 'utf8')
      : Buffer.from(entry.name_hex!, 'hex');
  if (entry.type !== undefined && UNIX_TYPES[entry.type] === undefined) {
    throw new Error(`unknown entry type ${entry.type} in the case table`);
  }
  return { raw, unixType: entry.type === undefined ? null : UNIX_TYPES[entry.type] };
}

const table = JSON.parse(fs.readFileSync(TABLE, 'utf8')) as {
  version: number;
  cases: Case[];
  archives: ArchiveCase[];
};

describe('the one archive entry rule (shared table)', () => {
  it('reads the table version this implementation knows', () => {
    expect(table.version).toBe(3);
    expect(table.cases.length).toBe(TABLE_CASES);
    expect(table.archives.length).toBe(TABLE_ARCHIVES);
  });

  it.each(table.cases.map((c) => [c.label, c] as const))('%s', (_label, testCase) => {
    const entries = testCase.entries.map(rawOf);
    if (testCase.refused === null) {
      expect(checkZipEntryNames(entries, testCase.max_nodes)).toHaveLength(testCase.entries.length);
      return;
    }
    let refusal: unknown;
    try {
      checkZipEntryNames(entries, testCase.max_nodes);
    } catch (err) {
      refusal = err;
    }
    expect(refusal).toBeInstanceOf(ZipEntryRefusal);
    const { code, entry, other } = refusal as ZipEntryRefusal;
    expect(code).toBe(testCase.refused.code);
    if (testCase.refused.entry !== undefined) expect(entry).toBe(testCase.refused.entry);
    expect(other).toBe(testCase.refused.other);
  });
});

/**
 * The shared table's real archives: this reader (`readCheckedZip`, over the
 * archive's bytes) checks each one's layout, turns its bytes into names, file
 * types and data, and gets the answer the daemon's reader gets
 * (`every_archive_of_the_shared_table`).
 */
describe('the shared table archives', () => {
  it.each(table.archives.map((c) => [c.label, c] as const))('%s', (_label, testCase) => {
    const bytes = Buffer.from(testCase.zip_base64, 'base64');
    let checked: ReturnType<typeof readCheckedZip> | undefined;
    let refusal: unknown;
    try {
      checked = readCheckedZip(bytes, testCase.max_bytes);
    } catch (err) {
      refusal = err;
    }
    if (testCase.refused === null) {
      expect(refusal).toBeUndefined();
      const files = Object.fromEntries(
        checked!.entries
          .filter((entry) => !entry.isDirectory)
          .map((entry) => [entry.name, entry.data.length])
      );
      expect(files).toEqual(testCase.files);
      return;
    }
    expect(refusal).toBeInstanceOf(ZipEntryRefusal);
    const { code, entry, other } = refusal as ZipEntryRefusal;
    expect(code).toBe(testCase.refused.code);
    if (testCase.refused.entry !== undefined) expect(entry).toBe(testCase.refused.entry);
    expect(other).toBe(testCase.refused.other);
  });
});

/**
 * The reader feeds the rule what the archive records, so a real archive gets the
 * table's answer: a symbolic link entry (made by Unix, mode `0o120000`) and a
 * second spelling of the manifest are refused before any data is read.
 */
describe('readCheckedZip', () => {
  it('refuses a symbolic link entry the archive records', () => {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    zip.addFile('src/link.py', Buffer.from('/etc/passwd'));
    const link = zip.getEntry('src/link.py')!;
    link.header.made = 0x0314;
    link.attr = (0o120777 << 16) >>> 0;
    const bytes = zip.toBuffer();

    expect(() => readCheckedZip(bytes)).toThrow(ZipEntryRefusal);
    try {
      readCheckedZip(bytes);
    } catch (err) {
      expect((err as ZipEntryRefusal).code).toBe('not-regular');
    }
  });

  it('reads a file a different system made, whose mode bits mean nothing, as a file', () => {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    const entry = zip.getEntry('manifest.json')!;
    entry.header.made = 0x0014; // MS-DOS
    entry.attr = (0o120777 << 16) >>> 0;

    expect(readCheckedZip(zip.toBuffer()).file('manifest.json')?.data.toString()).toBe('{}');
  });

  // adm-zip's `getEntry` keeps the LAST entry of a name, and its entry list
  // keeps every one; this reader parses the central directory itself and runs
  // the rule over every header, so a second entry of one name is seen and
  // refused. The archive is written with a placeholder name of the same length
  // and renamed in both of its headers afterwards, as a hostile archive carries
  // it (the daemon's `the_same_name_twice_is_refused_by_the_reader` builds the
  // same bytes).
  it('refuses the same name twice in the bytes of a real archive', () => {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{"a":1}'));
    zip.addFile('manifest.jsoX', Buffer.from('{}'));
    const bytes = zip.toBuffer();
    const needle = Buffer.from('manifest.jsoX');
    let renamed = 0;
    for (let at = bytes.indexOf(needle); at !== -1; at = bytes.indexOf(needle, at + 1)) {
      Buffer.from('manifest.json').copy(bytes, at);
      renamed += 1;
    }
    expect(renamed).toBe(2);

    const reread = new AdmZip(bytes);
    expect(reread.getEntries().map((entry) => entry.entryName)).toEqual([
      'manifest.json',
      'manifest.json',
    ]);
    let refusal: unknown;
    try {
      readCheckedZip(bytes);
    } catch (err) {
      refusal = err;
    }
    expect(refusal).toBeInstanceOf(ZipEntryRefusal);
    expect((refusal as ZipEntryRefusal).code).toBe('duplicate');
    expect((refusal as ZipEntryRefusal).other).toBe('manifest.json');
  });

  it('holds every entry, so the manifest a caller checks is the one written', () => {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{"name":"checked"}'));
    zip.addFile('src/main.py', Buffer.from('pass\n'));
    const checked = readCheckedZip(zip);

    expect(checked.file('manifest.json')?.data.toString()).toBe('{"name":"checked"}');
    expect(checked.entries.map((entry) => entry.name)).toEqual(['manifest.json', 'src/main.py']);
  });

  it('refuses an archive that expands past the limit', () => {
    const zip = new AdmZip();
    zip.addFile('a.txt', Buffer.alloc(64, 'a'));
    zip.addFile('b.txt', Buffer.alloc(64, 'b'));

    expect(() => readCheckedZip(zip, 100)).toThrow(/byte limit/);
    expect(readCheckedZip(zip, 128).entries).toHaveLength(2);
  });
});

/**
 * The bounds the daemon's reader enforces, enforced the same way: a bundle file
 * over the limit is refused before it is opened, and an entry is measured
 * while it inflates, never by the size it declares (adm-zip's own `getData`
 * inflated an entry declaring size 0 in full before any check ran).
 */
describe('the reader bounds', () => {
  it('refuses a bundle file over the limit before opening it', () => {
    const dir = tempDir();
    const file = path.join(dir, 'big.brxt');
    fs.writeFileSync(file, Buffer.alloc(0));
    fs.truncateSync(file, MAX_BUNDLE_BYTES + 1);

    expect(() => readCheckedZipFile(file)).toThrow(/larger than/);
  });

  it('reads a bundle file at or under the limit', () => {
    const dir = tempDir();
    const file = path.join(dir, 'small.brxt');
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    fs.writeFileSync(file, zip.toBuffer());

    expect(readCheckedZipFile(file).file('manifest.json')?.data.toString()).toBe('{}');
  });

  // Past the budget is too large, measured while inflating; within it, the
  // size the entry declares must still be its real size, so every reader of
  // the archive reads the same bytes.
  it('measures an entry that declares size 0 while it inflates', () => {
    const zip = new AdmZip();
    zip.addFile('big.txt', Buffer.alloc(1 << 20));
    const bytes = zip.toBuffer();
    // Declare the uncompressed size 0 in both headers, as a bomb carries it.
    const local = bytes.indexOf(Buffer.from('PK\x03\x04', 'latin1'));
    const central = bytes.indexOf(Buffer.from('PK\x01\x02', 'latin1'));
    bytes.writeUInt32LE(0, local + 22);
    bytes.writeUInt32LE(0, central + 24);

    expect(() => readCheckedZip(bytes, 4096)).toThrow(/byte limit/);
    expect(() => readCheckedZip(bytes, 1 << 20)).toThrow(/declared size/);
  });

  // A name's length is judged before anything else reads it. A 65,535-byte name
  // of one-letter segments drove adm-zip's entry list (every folder above every
  // name) to 6 GB and 27 s on the main thread; this reader parses the central
  // directory itself and refuses the name for its length in a moment.
  it('refuses a name of 65,535 bytes for its length, without building its folders', () => {
    const name = Buffer.from('a/'.repeat(32767) + 'a');
    expect(name.length).toBe(65535);
    const data = Buffer.from('x');
    const crc = zlib.crc32(data) >>> 0;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(1, 18);
    local.writeUInt32LE(1, 22);
    local.writeUInt16LE(name.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(0x0314, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(1, 20);
    central.writeUInt32LE(1, 24);
    central.writeUInt16LE(name.length, 28);
    const body = Buffer.concat([local, name, data]);
    const directory = Buffer.concat([central, name]);
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50, 0);
    end.writeUInt16LE(1, 8);
    end.writeUInt16LE(1, 10);
    end.writeUInt32LE(directory.length, 12);
    end.writeUInt32LE(body.length, 16);
    const bytes = Buffer.concat([body, directory, end]);

    const started = performance.now();
    let refusal: unknown;
    try {
      readCheckedZip(bytes);
    } catch (err) {
      refusal = err;
    }
    expect(performance.now() - started).toBeLessThan(2000);
    expect(refusal).toBeInstanceOf(ZipEntryRefusal);
    expect((refusal as ZipEntryRefusal).code).toBe('long-name');
  });
});

it.skipIf(process.platform === 'win32')(
  'refuses a linked package root before opening entries',
  () => {
    const dir = tempDir();
    try {
      const destination = path.join(dir, 'package');
      fs.mkdirSync(path.join(dir, 'notes'));
      fs.symlinkSync(path.join(dir, 'notes'), destination, 'dir');
      expect(() => safeExtractZip(readCheckedZip(new AdmZip()), destination)).toThrow(
        /package root/i
      );
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }
);
