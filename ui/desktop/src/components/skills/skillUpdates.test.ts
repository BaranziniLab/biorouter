import { describe, expect, it, vi } from 'vitest';
import type { BackupEntry, HistoryLine, SkillUpdateStatus } from '../../api';
import { SKILL_UPDATES_COPY } from './copy';
import { updateMenuItems, type RowUpdateHandlers, type RowUpdates } from './SkillUpdateControls';
import {
  backupText,
  historyLineText,
  needsPerson,
  newestFirst,
  sizeText,
  stateLine,
} from './skillUpdates';

vi.mock('../../api', () => ({}));

function backup(name: string, time: string, size = 2048): BackupEntry {
  return {
    name,
    size,
    meta: {
      reason: 'update',
      from: { version: '1.0.0', sha256: null },
      to: { version: '1.1.0', sha256: null },
      registryId: 'r-scripting',
      routine: true,
      time,
    },
  } as BackupEntry;
}

const handlers: RowUpdateHandlers = {
  onCheck: vi.fn(),
  onApply: vi.fn(),
  onKeep: vi.fn(),
  onSetUpdates: vi.fn(),
  onRestore: vi.fn(),
  onReplace: vi.fn(),
};

describe('the update helpers', () => {
  it('waits for a person only on a changed copy or a failure', () => {
    expect(needsPerson('changedLocally')).toBe(true);
    expect(needsPerson('failed')).toBe(true);
    for (const state of ['upToDate', 'updated', 'stopped', 'retired', 'superseded'] as const) {
      expect(needsPerson(state)).toBe(false);
    }
    expect(needsPerson(null)).toBe(false);
  });

  it("prefers the engine's sentence, else names the available version for a changed copy", () => {
    expect(stateLine({ state: 'failed', reason: 'Cut short.', availableVersion: null })).toBe(
      'Cut short.'
    );
    expect(stateLine({ state: 'changedLocally', reason: null, availableVersion: '1.2.0' })).toBe(
      `1.2.0 is available. ${SKILL_UPDATES_COPY.state.changedLocally}`
    );
    expect(stateLine({ state: 'retired', reason: null, availableVersion: null })).toBe(
      SKILL_UPDATES_COPY.state.retired
    );
  });

  it('writes a history line with its result and versions', () => {
    const line = {
      skill: 'r-scripting',
      registryId: 'r-scripting',
      from: { version: '1.1.0', sha256: null },
      to: { version: '1.2.0', sha256: null },
      digest: null,
      time: 'not a date',
      result: 'updated',
      door: null,
      backup: null,
      reason: null,
    } as HistoryLine;
    expect(historyLineText(line)).toBe('not a date · Updated 1.1.0 to 1.2.0');
    expect(
      historyLineText({ ...line, result: 'stopped', from: { version: '1.2.0', sha256: null } })
    ).toBe('not a date · Automatic updates stopped 1.2.0');
  });

  it('sizes and orders backups for the restore menu', () => {
    expect(sizeText(512)).toBe('512 B');
    expect(sizeText(4096)).toBe('4 KB');
    expect(sizeText(3.4 * 1024 * 1024)).toBe('3.4 MB');
    const old = backup('r-scripting/a', '2026-11-01T00:00:00Z');
    const recent = backup('r-scripting/b', '2026-12-01T00:00:00Z');
    expect(newestFirst([old, recent]).map((b) => b.name)).toEqual([
      'r-scripting/b',
      'r-scripting/a',
    ]);
    expect(backupText(recent)).toContain(`${SKILL_UPDATES_COPY.backupReason.update} · 2 KB`);
  });
});

describe('the row menu', () => {
  const tracked = (overrides: Partial<RowUpdates> = {}): RowUpdates => ({
    installId: 'r-scripting',
    summary: {
      installId: 'r-scripting',
      registryId: 'r-scripting',
      shape: 'single',
      version: '1.1.0',
      updates: 'auto',
      state: 'upToDate',
      availableVersion: '1.1.0',
    } as RowUpdates['summary'],
    status: null,
    replaceable: false,
    ...overrides,
  });
  const labels = (updates: RowUpdates | null) =>
    updateMenuItems(updates, handlers).map((item) =>
      'label' in item ? item.label : (item.kind ?? '')
    );

  it('is empty for a row that is not BAAM', () => {
    expect(updateMenuItems(null, handlers)).toEqual([]);
  });

  it('offers Check and Stop for a BAAM skill, and Resume once stopped', () => {
    expect(labels(tracked())).toEqual([
      'separator',
      SKILL_UPDATES_COPY.checkNow,
      SKILL_UPDATES_COPY.stop,
    ]);
    const stopped = tracked();
    stopped.summary = { ...stopped.summary!, updates: 'off' };
    expect(labels(stopped)).toContain(SKILL_UPDATES_COPY.resume);
    expect(labels(stopped)).not.toContain(SKILL_UPDATES_COPY.stop);
  });

  it('lists every backup under Restore, newest first, and restores the one chosen', () => {
    const items = updateMenuItems(
      tracked({
        status: {
          backups: [
            backup('r-scripting/old', '2026-11-01T00:00:00Z'),
            backup('r-scripting/new', '2026-12-01T00:00:00Z'),
          ],
        } as unknown as SkillUpdateStatus,
      }),
      handlers
    );
    const restores = items.filter(
      (item) => 'testId' in item && item.testId === 'skill-update-restore'
    );
    expect(restores).toHaveLength(2);
    (restores[0] as { onSelect: () => void }).onSelect();
    expect(handlers.onRestore).toHaveBeenCalledWith('r-scripting', 'r-scripting/new');
  });

  it('offers Replace only for a folder without a receipt that is named like a BAAM skill', () => {
    expect(labels(tracked({ summary: null, replaceable: true }))).toEqual([
      'separator',
      SKILL_UPDATES_COPY.replace,
    ]);
    expect(labels(tracked({ replaceable: true }))).not.toContain(SKILL_UPDATES_COPY.replace);
  });
});
