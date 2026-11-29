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
import AdmZip from 'adm-zip';
import {
  checkZipEntryNames,
  readCheckedZip,
  ZipEntryRefusal,
  type RawZipEntryName,
} from './safeZip';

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
  refused: { code: string; entry?: string; other?: string } | null;
}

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

const table = JSON.parse(fs.readFileSync(TABLE, 'utf8')) as { version: number; cases: Case[] };

describe('the one archive entry rule (shared table)', () => {
  it('reads the table version this implementation knows', () => {
    expect(table.version).toBe(1);
    expect(table.cases.length).toBeGreaterThan(40);
  });

  it.each(table.cases.map((c) => [c.label, c] as const))('%s', (_label, testCase) => {
    const entries = testCase.entries.map(rawOf);
    if (testCase.refused === null) {
      expect(checkZipEntryNames(entries)).toHaveLength(testCase.entries.length);
      return;
    }
    let refusal: unknown;
    try {
      checkZipEntryNames(entries);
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
    const reread = new AdmZip(zip.toBuffer());

    expect(() => readCheckedZip(reread)).toThrow(ZipEntryRefusal);
    try {
      readCheckedZip(reread);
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

    expect(readCheckedZip(new AdmZip(zip.toBuffer())).file('manifest.json')?.data.toString()).toBe(
      '{}'
    );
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
