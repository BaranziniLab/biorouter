import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { REMEMBERED_CHANGES, SettingChangeLedger } from './mainSettingChanges';

const ok = (result: boolean) => result === true;

describe('SettingChangeLedger', () => {
  it('writes a change once, however many windows apply it', async () => {
    const ledger = new SettingChangeLedger();
    let writes = 0;
    const write = () => {
      writes += 1;
      return true;
    };
    for (let window = 0; window < 3; window += 1) {
      await expect(ledger.once('set-wakelock', 'c-1', true, write, ok, () => true)).resolves.toBe(
        true
      );
    }
    expect(writes).toBe(1);
    expect(ledger.has('set-wakelock', 'c-1', true)).toBe(true);
  });

  it('does not remember a write that failed, so the next window writes again', async () => {
    const ledger = new SettingChangeLedger();
    const results = [false, true];
    let writes = 0;
    const write = () => {
      writes += 1;
      return results.shift() ?? true;
    };
    await expect(ledger.once('set-spellcheck', 'c-2', false, write, ok, () => true)).resolves.toBe(
      false
    );
    expect(ledger.has('set-spellcheck', 'c-2', false)).toBe(false);
    await expect(ledger.once('set-spellcheck', 'c-2', false, write, ok, () => true)).resolves.toBe(
      true
    );
    expect(writes).toBe(2);
    await ledger.once('set-spellcheck', 'c-2', false, write, ok, () => true);
    expect(writes).toBe(2);
  });

  it('does not remember a write that threw', async () => {
    const ledger = new SettingChangeLedger();
    let writes = 0;
    const failing = () => {
      writes += 1;
      throw new Error('disk full');
    };
    await expect(
      ledger.once('set-dock-icon', 'c-3', true, failing, ok, () => true)
    ).rejects.toThrow('disk full');
    expect(ledger.has('set-dock-icon', 'c-3', true)).toBe(false);
    await ledger.once(
      'set-dock-icon',
      'c-3',
      true,
      () => ((writes += 1), true),
      ok,
      () => true
    );
    expect(writes).toBe(2);
  });

  it('shares one write between windows that ask at the same moment', async () => {
    const ledger = new SettingChangeLedger();
    let writes = 0;
    let finish: (value: boolean) => void = () => {};
    const write = () => {
      writes += 1;
      return new Promise<boolean>((resolve) => {
        finish = resolve;
      });
    };
    const first = ledger.once('set-menu-bar-icon', 'c-4', false, write, ok, () => true);
    const second = ledger.once('set-menu-bar-icon', 'c-4', false, write, ok, () => true);
    await Promise.resolve();
    finish(true);
    await expect(Promise.all([first, second])).resolves.toEqual([true, true]);
    expect(writes).toBe(1);
  });

  it('keeps two writes of one change to one channel with different values', async () => {
    const ledger = new SettingChangeLedger();
    let writes = 0;
    const write = () => ((writes += 1), true);
    await ledger.once('set-menu-bar-icon', 'c-5', false, write, ok, () => true);
    await ledger.once('set-menu-bar-icon', 'c-5', true, write, ok, () => true);
    expect(writes).toBe(2);
  });

  it("always writes the person's own click, which carries no change id", async () => {
    const ledger = new SettingChangeLedger();
    let writes = 0;
    const write = () => ((writes += 1), true);
    await ledger.once('set-wakelock', undefined, true, write, ok, () => true);
    await ledger.once('set-wakelock', undefined, true, write, ok, () => true);
    await ledger.once('set-wakelock', '', true, write, ok, () => true);
    expect(writes).toBe(3);
  });

  it('forgets the oldest change past its limit', async () => {
    const ledger = new SettingChangeLedger(2);
    const write = () => true;
    await ledger.once('set-wakelock', 'a', true, write, ok, () => true);
    await ledger.once('set-wakelock', 'b', true, write, ok, () => true);
    await ledger.once('set-wakelock', 'c', true, write, ok, () => true);
    expect(ledger.has('set-wakelock', 'a', true)).toBe(false);
    expect(ledger.has('set-wakelock', 'c', true)).toBe(true);
    expect(REMEMBERED_CHANGES).toBe(64);
  });
});

describe("main.ts's own setting handlers", () => {
  const MAIN = readFileSync(join(__dirname, '..', 'main.ts'), 'utf8');
  const CHANNELS = [
    'set-menu-bar-icon',
    'set-dock-icon',
    'set-wakelock',
    'set-spellcheck',
    'dictation:anywhere:set',
    'dictation:fn:set',
    'dictation:insert:set',
  ];

  it.each(CHANNELS)('routes %s through the ledger', (channel) => {
    const start = MAIN.indexOf(`ipcMain.handle('${channel}'`);
    expect(start).toBeGreaterThan(-1);
    const handler = MAIN.slice(start, start + 500);
    expect(handler.replace(/\s+/g, ' ')).toContain(`settingChanges.once( '${channel}', changeId,`);
  });

  it('keeps no second dedupe that records before the write', () => {
    expect(MAIN).not.toContain('isRepeatedSettingChange');
    expect(MAIN).toContain('const settingChanges = new SettingChangeLedger();');
  });
});
