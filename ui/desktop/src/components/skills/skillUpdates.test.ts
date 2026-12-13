import { describe, expect, it, vi } from 'vitest';
import type { BackupEntry, HistoryLine, SkillUpdateStatus } from '../../api';
import { SKILLS_COPY, SKILL_UPDATES_COPY } from './copy';
import { updateMenuItems, type RowUpdateHandlers, type RowUpdates } from './SkillUpdateControls';
import {
  backupText,
  applyWaitingSkillUpdates,
  checkSelectedUpdates,
  editedCopies,
  historyLineText,
  leftoverCopies,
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
  onDeleteSaved: vi.fn(),
};

describe('the update helpers', () => {
  it('never submits an empty target list or bulk approval', async () => {
    await expect(checkSelectedUpdates([])).rejects.toThrow('Choose at least one skill');
    await expect(applyWaitingSkillUpdates([])).rejects.toThrow('Choose one skill');
    await expect(applyWaitingSkillUpdates(['one', 'two'])).rejects.toThrow('Choose one skill');
  });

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
    // Saved copies can be deleted from the same menu, after a confirmation.
    const remove = items.find(
      (item) => 'testId' in item && item.testId === 'skill-update-delete-saved'
    ) as { label: string; onSelect: () => void };
    expect(remove.label).toBe(SKILL_UPDATES_COPY.deleteSaved);
    remove.onSelect();
    expect(handlers.onDeleteSaved).toHaveBeenCalledWith('r-scripting');
    expect(labels(tracked())).not.toContain(SKILL_UPDATES_COPY.deleteSaved);
  });

  it('offers Replace only for a folder without a receipt that is named like a BAAM skill', () => {
    expect(labels(tracked({ summary: null, replaceable: true }))).toEqual([
      'separator',
      SKILL_UPDATES_COPY.replace,
    ]);
    expect(labels(tracked({ replaceable: true }))).not.toContain(SKILL_UPDATES_COPY.replace);
  });

  it('offers only Replace for a copy nothing ties to BAAM: no check, no stop', () => {
    const notTracked = tracked({
      summary: null,
      replaceable: true,
      status: {
        installId: 'r-scripting',
        state: 'notTracked',
        backups: [],
      } as unknown as SkillUpdateStatus,
    });
    expect(labels(notTracked)).toEqual(['separator', SKILL_UPDATES_COPY.replace]);
    expect(SKILL_UPDATES_COPY.state.notTracked).toContain('not updated');
  });
});

describe('saved copies of removed skills', () => {
  const status = (installId: string, count: number) =>
    ({
      installId,
      state: 'notListed',
      backups: Array.from({ length: count }, (_, i) =>
        backup(`${installId}/${i}`, `2026-11-0${i + 1}T00:00:00Z`)
      ),
    }) as unknown as SkillUpdateStatus;

  it('lists only ids no row shows that still have copies, by name', () => {
    const byId = new Map([
      ['zeta', status('zeta', 1)],
      ['alpha', status('alpha', 2)],
      ['installed', status('installed', 1)],
      ['empty', status('empty', 0)],
    ]);
    expect(leftoverCopies(byId, new Set(['installed'])).map((s) => s.installId)).toEqual([
      'alpha',
      'zeta',
    ]);
  });

  it('counts only the copies of your edits as kept by a removal', () => {
    const routine = backup('demo/1', '2026-11-01T00:00:00Z');
    const edited = {
      ...backup('demo/2', '2026-11-02T00:00:00Z'),
      meta: { ...routine.meta, reason: 'changed', routine: false },
    } as BackupEntry;
    expect(editedCopies([routine, edited]).map((b) => b.name)).toEqual(['demo/2']);
    expect(editedCopies(null)).toEqual([]);
    expect(SKILLS_COPY.confirmDeleteKeepsEditedCopies(1)).toBe(
      '1 earlier copy of your edits is kept; delete it on the Skills page.'
    );
  });
});
