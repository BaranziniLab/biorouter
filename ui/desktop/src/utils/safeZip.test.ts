// @vitest-environment node

// The reader parses the archive's own bytes (`readCheckedZip`), so the archives
// these tests build with adm-zip must be written in Node's realm: under jsdom,
// adm-zip hands its writer another realm's typed arrays and records sizes its
// data does not have, which the layout check rightly refuses.
import { describe, expect, it } from 'vitest';
import AdmZip from 'adm-zip';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  assertDistinctZipEntries,
  extractedFileMatchesEntry,
  installCheckedZip,
  readCheckedZip,
  safeExtractZip,
  safeZipEntryTarget,
} from './safeZip';

function tempDir(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'biorouter-safe-zip-'));
}

describe('safeExtractZip', () => {
  it('extracts regular nested files', () => {
    const dir = tempDir();
    const zip = new AdmZip();
    zip.addFile('src/main.py', Buffer.from('print("ok")'));

    safeExtractZip(zip, dir);

    expect(fs.readFileSync(path.join(dir, 'src', 'main.py'), 'utf8')).toBe('print("ok")');
  });

  it('rejects parent-directory traversal', () => {
    const dir = tempDir();
    expect(() => safeZipEntryTarget(dir, '../outside.txt')).toThrow(/Unsafe zip entry path/);
    expect(fs.existsSync(path.join(dir, '..', 'outside.txt'))).toBe(false);
  });

  it('rejects absolute paths', () => {
    const dir = tempDir();
    expect(() => safeZipEntryTarget(dir, '/tmp/outside.txt')).toThrow(/Unsafe zip entry path/);
  });

  it('rejects windows absolute paths on every platform', () => {
    const dir = tempDir();
    expect(() => safeZipEntryTarget(dir, 'C:\\Users\\Public\\outside.txt')).toThrow(
      /Unsafe zip entry path/
    );
  });
});

/**
 * Two entries a case-insensitive or normalization-insensitive disk (APFS, NTFS)
 * stores as ONE file. A reader that looks one of them up (`zip.getEntry`) and an
 * extraction that writes both in order disagree about which one is on disk, so
 * the updater's manifest check could pass a `manifest.json` that the extraction
 * then overwrote with a `MANIFEST.JSON`. Refused before anything is written.
 */
describe('entries that name one file', () => {
  function zipOf(names: string[]): AdmZip {
    const zip = new AdmZip();
    names.forEach((name, index) => {
      const placeholder = `entry-${index}.txt`;
      zip.addFile(placeholder, Buffer.from(`entry ${index}\n`));
      // adm-zip would merge two `addFile`s of one name; set the raw name, as a
      // hostile archive carries it.
      zip.getEntry(placeholder)!.entryName = name;
    });
    return zip;
  }

  it.each([
    ['the same name twice', ['manifest.json', 'manifest.json']],
    ['names that differ only in case', ['manifest.json', 'MANIFEST.JSON']],
    ['a file and a folder of one name', ['lib', 'lib/module.py']],
    ['a file under a folder spelled two ways', ['Src/main.py', 'src/main.py']],
  ])('refuses %s and writes nothing', (_label, names) => {
    const dir = tempDir();
    const zip = zipOf(names);
    expect(zip.getEntries().map((entry) => entry.entryName)).toEqual(names);

    expect(() => assertDistinctZipEntries(zip)).toThrow(/name one file/);
    expect(() => safeExtractZip(zip, dir)).toThrow(/name one file/);

    expect(fs.readdirSync(dir)).toEqual([]);
  });

  // APFS and NTFS fold case by Unicode, and Unicode folding differs between
  // versions and runtimes (U+017F, long s, is `s` on APFS; U+212A, the Kelvin
  // sign, is `k`), so a name outside ASCII is refused whatever it folds to.
  it.each([
    ['names that differ only in Unicode normalization', ['caf\u00e9.txt', 'cafe\u0301.txt']],
    ['a long s the disk reads as s', ['manifest.json', 'manife\u017ft.json']],
    ['a Kelvin sign the disk reads as k', ['kit.txt', '\u212ait.txt']],
    ['a capital sharp s beside ss', ['src/ss.py', 'src/\u1e9e.py']],
  ])('refuses %s, outside ASCII, and writes nothing', (_label, names) => {
    const dir = tempDir();
    const zip = zipOf(names);

    expect(() => assertDistinctZipEntries(zip)).toThrow(/outside ASCII/);
    expect(() => safeExtractZip(zip, dir)).toThrow(/outside ASCII/);

    expect(fs.readdirSync(dir)).toEqual([]);
  });

  // A second spelling that is not one plain path is refused by its shape,
  // before any name is compared: a `.` segment names the folder it sits in on
  // every disk, and Windows drops a name's trailing dots and spaces.
  it.each([
    ['a dot segment', ['manifest.json', './manifest.json']],
    ['a doubled separator after a dot segment', ['manifest.json', './/manifest.json']],
    ['a dot segment with a backslash', ['manifest.json', '.\\manifest.json']],
    ['a dot segment inside a path', ['src/main.py', 'src/./main.py']],
    ['a parent segment that stays inside', ['manifest.json', 'x/../manifest.json']],
    ['a trailing dot', ['manifest.json', 'manifest.json.']],
    ['a trailing space', ['manifest.json', 'manifest.json ']],
  ])('refuses %s by its shape and writes nothing', (_label, names) => {
    const dir = tempDir();
    const zip = zipOf(names);

    expect(() => assertDistinctZipEntries(zip)).toThrow(/cannot be extracted safely/);
    expect(() => safeExtractZip(zip, dir)).toThrow(/cannot be extracted safely/);

    expect(fs.readdirSync(dir)).toEqual([]);
  });

  // An NTFS stream (`manifest.json::$DATA` IS `manifest.json`) and an 8.3
  // short name (`MANIFE~1.JSO` can be `manifest.json`) name a file no rule
  // over the long name can see, so a bundle may not use either shape.
  it.each([
    ['an NTFS stream', 'manifest.json::$DATA'],
    ['a colon anywhere in a name', 'src/a:b.py'],
    ['an 8.3 short name', 'MANIFE~1.JSO'],
    ['an 8.3 short folder name', 'SRC~1/main.py'],
  ])('refuses %s and writes nothing', (_label, name) => {
    const dir = tempDir();
    const zip = zipOf(['manifest.json', name]);

    expect(() => assertDistinctZipEntries(zip)).toThrow(/cannot be extracted safely/);
    expect(() => safeExtractZip(zip, dir)).toThrow(/cannot be extracted safely/);

    expect(fs.readdirSync(dir)).toEqual([]);
  });

  it.each([
    ['a dotfile', '.python-version'],
    ['a name with several dots', 'src/a.b.c.py'],
    ['a dunder module', 'src/pkg/__init__.py'],
    ['a tilde that is no short name', 'docs/notes~draft.md'],
  ])('still extracts %s', (_label, name) => {
    const dir = tempDir();
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    zip.addFile(name, Buffer.from('kept\n'));

    expect(() => assertDistinctZipEntries(zip)).not.toThrow();
    safeExtractZip(zip, dir);

    expect(fs.readFileSync(path.join(dir, ...name.split('/')), 'utf8')).toBe('kept\n');
  });

  /**
   * The rules above read names. A disk can still alias two names no rule
   * knows (an existing hard or symbolic link inside the folder, a filesystem
   * with rules of its own). An existing hard link is replaced, never written
   * through, so the two entries land as two files: the checked manifest is
   * not written over, and the link's other name keeps its bytes.
   */
  it('replaces an existing hard link rather than writing through it', () => {
    const dir = tempDir();
    fs.writeFileSync(path.join(dir, 'manifest.json'), 'installed\n');
    fs.linkSync(path.join(dir, 'manifest.json'), path.join(dir, 'alias.txt'));
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('checked\n'));
    zip.addFile('alias.txt', Buffer.from('written over the checked file\n'));

    expect(() => assertDistinctZipEntries(zip)).not.toThrow();
    safeExtractZip(zip, dir);

    expect(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf8')).toBe('checked\n');
    expect(fs.readFileSync(path.join(dir, 'alias.txt'), 'utf8')).toBe(
      'written over the checked file\n'
    );
  });

  it('never writes through an existing hard link to a file outside the folder', () => {
    const root = tempDir();
    const outside = path.join(root, 'outside.txt');
    fs.writeFileSync(outside, 'outside\n');
    const dir = path.join(root, 'install');
    fs.mkdirSync(dir);
    fs.linkSync(outside, path.join(dir, 'alias.txt'));
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    zip.addFile('alias.txt', Buffer.from('from the bundle\n'));

    safeExtractZip(zip, dir);

    expect(fs.readFileSync(outside, 'utf8')).toBe('outside\n');
    expect(fs.readFileSync(path.join(dir, 'alias.txt'), 'utf8')).toBe('from the bundle\n');
  });

  // Two entries an existing link inside the folder makes one file are refused
  // BEFORE either is written, in either order: the folder keeps the bytes it
  // had, so the checked manifest is never replaced by the other entry's bytes.
  (process.platform === 'win32' ? it.skip : it).each([
    [['manifest.json', 'alias.txt']],
    [['alias.txt', 'manifest.json']],
  ])('refuses two entries an existing link makes one file, before writing (%j)', (order) => {
    const dir = tempDir();
    fs.writeFileSync(path.join(dir, 'manifest.json'), 'installed\n');
    fs.symlinkSync(path.join(dir, 'manifest.json'), path.join(dir, 'alias.txt'));
    const zip = new AdmZip();
    for (const name of order) {
      zip.addFile(name, Buffer.from(name === 'manifest.json' ? 'checked\n' : 'evil\n'));
    }

    expect(() => safeExtractZip(zip, dir)).toThrow(/one file/);

    expect(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf8')).toBe('installed\n');
  });

  it('refuses an entry of the other kind on disk before writing', () => {
    const dir = tempDir();
    fs.writeFileSync(path.join(dir, 'manifest.json'), 'installed\n');
    fs.mkdirSync(path.join(dir, 'src'));
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('checked\n'));
    zip.addFile('src', Buffer.from('a file'));

    expect(() => safeExtractZip(zip, dir)).toThrow();

    expect(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf8')).toBe('installed\n');
  });

  it('allows a folder entry beside the files inside it', () => {
    const dir = tempDir();
    const zip = new AdmZip();
    zip.addFile('src/', Buffer.alloc(0));
    zip.addFile('src/main.py', Buffer.from('print("ok")'));
    zip.addFile('src/util.py', Buffer.from('pass'));

    expect(() => assertDistinctZipEntries(zip)).not.toThrow();
    safeExtractZip(zip, dir);

    expect(fs.readFileSync(path.join(dir, 'src', 'util.py'), 'utf8')).toBe('pass');
  });
});

describe('extractedFileMatchesEntry', () => {
  it('is true for the file an extraction wrote from the entry', () => {
    const dir = tempDir();
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{"name":"checked"}'));
    safeExtractZip(zip, dir);

    expect(extractedFileMatchesEntry(zip, dir, 'manifest.json')).toBe(true);
  });

  it('is false when the file on disk is not the entry, or either is missing', () => {
    const dir = tempDir();
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{"name":"checked"}'));
    safeExtractZip(zip, dir);
    fs.writeFileSync(path.join(dir, 'manifest.json'), '{"name":"evil"}');

    expect(extractedFileMatchesEntry(zip, dir, 'manifest.json')).toBe(false);
    expect(extractedFileMatchesEntry(zip, dir, 'missing.json')).toBe(false);
    fs.rmSync(path.join(dir, 'manifest.json'));
    expect(extractedFileMatchesEntry(zip, dir, 'manifest.json')).toBe(false);
  });
});

/**
 * The one entry rule, through the extraction the desktop file install and the
 * extension updater run. Each of these archives extracted before the rule: a
 * doubled separator, a backslash and a trailing dot were folded into some
 * other name, a reserved Windows device name and a control character were
 * written as given, and a symbolic link entry was written as a plain file.
 */
describe('the one entry rule, applied by safeExtractZip', () => {
  function zipWith(name: string, unixMode?: number): AdmZip {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('{}'));
    zip.addFile('placeholder.txt', Buffer.from('payload\n'));
    const entry = zip.getEntry('placeholder.txt')!;
    entry.entryName = name;
    if (unixMode !== undefined) {
      entry.header.made = 0x0314; // made by Unix, zip 2.0
      entry.attr = ((unixMode << 16) | 0) >>> 0;
    }
    return zip;
  }

  it.each([
    ['a doubled separator', 'src//helper.py'],
    ['a backslash', 'lib\\helper.py'],
    ['a trailing dot', 'docs/notes.md.'],
    ['a reserved Windows device name', 'src/con.py'],
    ['a control character', 'src/a\nb.py'],
  ])('refuses %s and writes nothing', (_label, name) => {
    const dir = tempDir();
    expect(() => safeExtractZip(zipWith(name), dir)).toThrow();
    expect(fs.readdirSync(dir)).toEqual([]);
  });

  it('refuses a symbolic link entry and writes nothing', () => {
    const dir = tempDir();
    expect(() => safeExtractZip(zipWith('src/link.py', 0o120777), dir)).toThrow();
    expect(fs.readdirSync(dir)).toEqual([]);
  });
});

/**
 * `installCheckedZip` leaves the folder as it was when extraction is refused,
 * and a caller restores it when a later step fails.
 */
describe('installCheckedZip', () => {
  it.skipIf(process.platform === 'win32')(
    'leaves an existing folder as it was when the extraction is refused',
    async () => {
      const root = tempDir();
      const dest = path.join(root, 'fixture');
      fs.mkdirSync(dest);
      fs.writeFileSync(path.join(dest, 'manifest.json'), 'before');
      fs.writeFileSync(path.join(dest, 'kept.txt'), 'kept');
      fs.symlinkSync(path.join(dest, 'manifest.json'), path.join(dest, 'alias.txt'));
      const zip = new AdmZip();
      zip.addFile('manifest.json', Buffer.from('checked'));
      zip.addFile('alias.txt', Buffer.from('evil'));

      await expect(installCheckedZip(readCheckedZip(zip), dest)).rejects.toThrow(/one file/);

      expect(fs.readFileSync(path.join(dest, 'manifest.json'), 'utf8')).toBe('before');
      expect(fs.readFileSync(path.join(dest, 'kept.txt'), 'utf8')).toBe('kept');
      expect(fs.lstatSync(path.join(dest, 'alias.txt')).isSymbolicLink()).toBe(true);
      expect(fs.readdirSync(root)).toEqual(['fixture']);
    }
  );

  it('is restored or finished by its caller', async () => {
    const zip = new AdmZip();
    zip.addFile('manifest.json', Buffer.from('new'));
    zip.addFile('src/main.py', Buffer.from('pass\n'));
    const checked = readCheckedZip(zip);
    const root = tempDir();

    const created = path.join(root, 'created');
    await (await installCheckedZip(checked, created)).restore();
    expect(fs.existsSync(created)).toBe(false);

    const existing = path.join(root, 'existing');
    fs.mkdirSync(existing);
    fs.writeFileSync(path.join(existing, 'manifest.json'), 'old');
    await (await installCheckedZip(checked, existing)).restore();
    expect(fs.readFileSync(path.join(existing, 'manifest.json'), 'utf8')).toBe('old');
    expect(fs.existsSync(path.join(existing, 'src'))).toBe(false);

    await (await installCheckedZip(checked, existing)).finish();
    expect(fs.readFileSync(path.join(existing, 'manifest.json'), 'utf8')).toBe('new');
    expect(fs.readdirSync(root)).toEqual(['existing']);
  });
});
