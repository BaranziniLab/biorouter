import { showLocal, openCard, rowOf } from './skillsViewTestHelpers';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import SkillsView from './SkillsView';
import { SKILLS_COPY, SKILL_UPDATES_COPY } from './copy';
import { resetMarketplaceCreditsForTest } from '../baam/credits';
import { menuKeys } from '../../test/menuKeys';
import { CARD_COPY } from '../library/copy';
import { fact } from '../library/cardTestHelpers';
import type {
  BackupEntry,
  BaamSummary,
  CatalogSkill,
  CatalogView,
  SkillUpdateStatus,
  SkillUpdatesOverview,
} from '../../api';

/**
 * The Skills page's BAAM update controls (docs/extensions/skill-updates.md, "Surfaces"): a
 * current item shows only a quiet version; an item that waits for the person shows one line and
 * its actions; the strip counts them; every person's change sends the user-action proof.
 */

const mocks = vi.hoisted(() => ({
  skillCatalogHandler: vi.fn(),
  upsert: vi.fn(),
  refreshSkillCatalog: vi.fn(),
  skillUpdatesStatus: vi.fn(),
  applySkillUpdates: vi.fn(),
  setSkillUpdateSettings: vi.fn(),
  restoreSkillBackup: vi.fn(),
  deleteSkillBackups: vi.fn(),
  checkSkillUpdates: vi.fn(),
  checkSelectedSkillUpdates: vi.fn(),
  installSkillPackage: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock('../ConfigContext', () => ({ useConfig: () => ({ config: {}, upsert: mocks.upsert }) }));
vi.mock('../settings/capabilities/CapabilitiesSection', () => ({ CapabilityDefault: () => null }));

vi.mock('../library/catalog', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../library/catalog')>()),
  useLibraryRegistry: () => ({
    load: { registry: { skills: [], extensions: [] }, live: true },
    loading: false,
    refresh: vi.fn(),
  }),
}));
vi.mock('../../api', () => ({
  skillCatalogHandler: (...a: unknown[]) => mocks.skillCatalogHandler(...a),
  refreshSkillCatalog: (...a: unknown[]) => mocks.refreshSkillCatalog(...a),
  skillUpdatesStatus: (...a: unknown[]) => mocks.skillUpdatesStatus(...a),
  applySkillUpdates: (...a: unknown[]) => mocks.applySkillUpdates(...a),
  setSkillUpdateSettings: (...a: unknown[]) => mocks.setSkillUpdateSettings(...a),
  restoreSkillBackup: (...a: unknown[]) => mocks.restoreSkillBackup(...a),
  deleteSkillBackups: (...a: unknown[]) => mocks.deleteSkillBackups(...a),
  checkSelectedSkillUpdates: (...a: unknown[]) => mocks.checkSelectedSkillUpdates(...a),
  checkSkillUpdates: (...a: unknown[]) => mocks.checkSkillUpdates(...a),
  installSkillPackage: (...a: unknown[]) => mocks.installSkillPackage(...a),
  setSessionSkills: vi.fn(),
  removeSkillPackage: vi.fn(),
  claimSkillUpdateNotices: vi.fn(),
  skillUpdateHistory: vi.fn(async () => ({ data: [] })),
}));

vi.mock('../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof-of-person' }),
}));

vi.mock('../../store/skillOverrides', () => ({
  loadSkillOverrides: vi.fn(async () => true),
  saveSkillOverrides: vi.fn(async () => undefined),
  setSkillOverride: vi.fn(),
  isSkillEnabled: () => true,
  getSkillOverrides: () => new Map(),
}));

vi.mock('../../toasts', () => ({
  toastSuccess: mocks.toastSuccess,
  toastError: mocks.toastError,
  toastInfo: mocks.toastInfo,
}));

vi.mock('../Layout/MainPanelLayout', () => ({
  MainPanelLayout: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../Layout/ReadableContent', () => ({
  ReadableContent: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../ui/scroll-area', () => ({
  ScrollArea: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../baam/BrowseSkillsModal', () => ({ default: () => null }));
vi.mock('../artifacts/ArtifactViewer', () => ({ default: () => null }));
vi.mock('./AddSkillModal', () => ({ default: () => null }));
vi.mock('./CustomSkillModal', () => ({ default: () => null }));

const state = {
  machineEnabled: true,
  session: 'default' as const,
  sessionViaBundle: false,
  hiddenContext: false,
  effective: true,
};

function summary(id: string, overrides: Partial<BaamSummary> = {}): BaamSummary {
  return {
    installId: id,
    registryId: id,
    shape: 'single',
    version: '1.1.0',
    updates: 'auto',
    state: 'upToDate',
    availableVersion: '1.1.0',
    ...overrides,
  } as BaamSummary;
}

function skill(name: string, overrides: Partial<CatalogSkill> = {}): CatalogSkill {
  return {
    name,
    description: `${name} does things`,
    slug: name,
    directory: `/skills/${name}`,
    sourceRoot: '/skills',
    source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
    bundle: null,
    builtin: false,
    state,
    ...overrides,
  } as CatalogSkill;
}

function status(id: string, overrides: Partial<SkillUpdateStatus> = {}): SkillUpdateStatus {
  return {
    installId: id,
    registryId: id,
    shape: 'single',
    installedVersion: '1.1.0',
    availableVersion: '1.1.0',
    digest: null,
    state: 'upToDate',
    reason: null,
    updates: 'auto',
    managed: true,
    action: null,
    checkedAt: '2026-12-05T10:00:00Z',
    backups: [],
    latest: null,
    ...overrides,
  } as SkillUpdateStatus;
}

function overview(items: SkillUpdateStatus[]): SkillUpdatesOverview {
  return {
    items,
    needsYou: items.filter((i) => i.state === 'changedLocally' || i.state === 'failed').length,
  } as SkillUpdatesOverview;
}

function serve(skills: CatalogSkill[], items: SkillUpdateStatus[]) {
  const full: CatalogView = { generation: 1, roots: [], skills, bundles: [] };
  mocks.skillCatalogHandler.mockResolvedValue({ data: full });
  mocks.refreshSkillCatalog.mockResolvedValue({ data: full });
  mocks.skillUpdatesStatus.mockResolvedValue({ data: overview(items) });
}

const PROOF = { headers: { 'X-User-Action': 'proof-of-person' }, throwOnError: true };

beforeEach(() => {
  vi.clearAllMocks();
  resetMarketplaceCreditsForTest();
  // @ts-expect-error test shim
  window.electron = { openDirectoryInExplorer: vi.fn(), readFile: vi.fn() };
});

describe('SkillsView BAAM updates', () => {
  it('leaves a current BAAM skill with nothing to do on its row, and its version in its card', async () => {
    serve(
      [skill('r-scripting', { baam: summary('r-scripting') }), skill('my-own-skill')],
      [status('r-scripting')]
    );
    render(<SkillsView />);
    await showLocal();
    const row = await rowOf('r-scripting');
    expect(row).not.toHaveTextContent('1.1.0');
    expect(within(row).queryByTestId('skill-update-version')).toBeNull();
    expect(within(row).queryByTestId('skill-update-info')).toBeNull();
    expect(within(row).queryByTestId('skill-update-actions')).toBeNull();
    expect(screen.queryByTestId('skill-updates-strip')).toBeNull();

    const card = await openCard('r-scripting');
    expect(fact(card, CARD_COPY.version)).toBe(
      CARD_COPY.version + ' 1.1.0' + SKILL_UPDATES_COPY.state.upToDate
    );
    fireEvent.click(within(card).getByRole('button', { name: 'Close' }));
    // A person's own skill carries none of it.
    expect(fact(await openCard('my-own-skill'), CARD_COPY.version)).toBeNull();
  });

  it('waits for the first read of updates, so no row moves as it lands', async () => {
    // Only the updates read says `managed` is Biorouter's: its catalog row carries no summary.
    const items = [status('managed', { registryId: 'managed' })];
    serve([skill('managed'), skill('my-own-skill')], items);
    let answer!: (value: unknown) => void;
    mocks.skillUpdatesStatus.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    render(<SkillsView />);
    await waitFor(() => expect(mocks.skillUpdatesStatus).toHaveBeenCalledTimes(2));
    expect(screen.getByRole('status', { name: 'Loading skills' })).toBeInTheDocument();
    expect(document.querySelector('[data-skill-row]')).toBeNull();

    answer({ data: overview(items) });
    await showLocal();
    const personal = screen.getByRole('heading', { name: /^Personal/ }).closest('section');
    expect(personal).toContainElement(await rowOf('my-own-skill'));
    expect(personal).not.toContainElement(await rowOf('managed'));
    expect(screen.queryByRole('status', { name: 'Loading skills' })).toBeNull();
  });

  it('shows the list when the updates cannot be read', async () => {
    serve([skill('my-own-skill')], []);
    mocks.skillUpdatesStatus.mockRejectedValue(new Error('unreachable'));
    render(<SkillsView />);
    expect(await rowOf('my-own-skill')).toBeInTheDocument();
    expect(screen.queryByRole('status', { name: 'Loading skills' })).toBeNull();
  });

  it('counts waiting skills in the strip, and Review narrows the list to them', async () => {
    const user = userEvent.setup();
    serve(
      [
        skill('r-scripting', { baam: summary('r-scripting', { state: 'changedLocally' }) }),
        skill('python-scripting', { baam: summary('python-scripting') }),
      ],
      [
        status('r-scripting', {
          state: 'changedLocally',
          availableVersion: '1.2.0',
          action: 'update',
        }),
        status('python-scripting'),
      ]
    );
    render(<SkillsView />);
    await showLocal();
    const strip = await screen.findByTestId('skill-updates-strip');
    expect(strip).toHaveTextContent(SKILL_UPDATES_COPY.needYou(1));
    // Edited copies require a separate decision on the card.
    const row = await rowOf('r-scripting');
    expect(row).toHaveTextContent('1.2.0 is available.');
    expect(row).toHaveTextContent(SKILL_UPDATES_COPY.state.changedLocally);
    expect(row).not.toHaveTextContent('r-scripting does things');
    const card = await openCard('r-scripting');
    within(card).getByRole('button', { name: /Update/ });
    within(card).getByRole('button', { name: /Keep my version/ });
    expect(card).toHaveTextContent('Keeping your version stops automatic updates');
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    await user.click(within(strip).getByRole('button', { name: SKILL_UPDATES_COPY.review }));
    await waitFor(() => expect(screen.queryByText('python-scripting')).toBeNull());
    expect(screen.getByText('r-scripting')).toBeInTheDocument();
    await user.click(within(strip).getByRole('button', { name: SKILL_UPDATES_COPY.showAll }));
    expect(await screen.findByText('python-scripting')).toBeInTheDocument();
  });

  it('applies a waiting update with the proof, and says nothing when it went through', async () => {
    const user = userEvent.setup();
    serve(
      [skill('r-scripting', { baam: summary('r-scripting', { state: 'changedLocally' }) })],
      [
        status('r-scripting', {
          state: 'changedLocally',
          availableVersion: '1.2.0',
          action: 'update',
        }),
      ]
    );
    mocks.applySkillUpdates.mockResolvedValue({
      data: { overview: overview([status('r-scripting', { state: 'updated' })]) },
    });
    render(<SkillsView />);
    await showLocal();
    const card = await openCard('r-scripting');
    await user.click(within(card).getByRole('button', { name: /Update/ }));
    await waitFor(() =>
      expect(mocks.applySkillUpdates).toHaveBeenCalledWith({
        body: { ids: ['r-scripting'] },
        ...PROOF,
      })
    );
    // The answer replaced the row's state: nothing waits any more.
    await waitFor(() => expect(screen.queryByTestId('skill-updates-strip')).toBeNull());
    // No success toast for an update.
    expect(mocks.toastInfo).not.toHaveBeenCalled();
    expect(mocks.setSkillUpdateSettings).not.toHaveBeenCalled();
  });

  it("keeps the person's version with the proof, and applies nothing", async () => {
    const user = userEvent.setup();
    serve(
      [skill('r-scripting', { baam: summary('r-scripting', { state: 'changedLocally' }) })],
      [
        status('r-scripting', {
          state: 'changedLocally',
          availableVersion: '1.2.0',
          action: 'update',
        }),
      ]
    );
    mocks.setSkillUpdateSettings.mockResolvedValue({
      data: { overview: overview([status('r-scripting', { state: 'stopped', updates: 'off' })]) },
    });
    render(<SkillsView />);
    await showLocal();
    const card = await openCard('r-scripting');
    await user.click(within(card).getByRole('button', { name: /Keep my version/ }));
    await waitFor(() =>
      expect(mocks.setSkillUpdateSettings).toHaveBeenCalledWith({
        body: { id: 'r-scripting', updates: 'off', keep: true },
        ...PROOF,
      })
    );
    expect(mocks.applySkillUpdates).not.toHaveBeenCalled();
  });

  it('says a refused change in its own words', async () => {
    const user = userEvent.setup();
    serve(
      [skill('r-scripting', { baam: summary('r-scripting', { state: 'failed' }) })],
      [status('r-scripting', { state: 'failed', reason: 'The download was cut short.' })]
    );
    mocks.checkSelectedSkillUpdates.mockRejectedValue(new Error('This changes a person’s skills.'));
    render(<SkillsView />);
    await showLocal();
    const row = await rowOf('r-scripting');
    expect(row).toHaveTextContent('The download was cut short.');
    await user.click(within(await openCard('r-scripting')).getByRole('button', { name: /Update/ }));
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith({
        title: SKILL_UPDATES_COPY.actionFailed('r-scripting'),
        msg: 'This changes a person’s skills.',
      })
    );
    expect(mocks.applySkillUpdates).not.toHaveBeenCalled();
    expect(mocks.checkSelectedSkillUpdates).toHaveBeenCalledWith({
      ...PROOF,
      body: { ids: ['r-scripting'] },
    });
    // A failed update has no Keep my version.
    expect(
      within(screen.getByRole('dialog')).queryByRole('button', { name: /Keep my version/ })
    ).toBeNull();
  });

  it('offers Stop, and each backup to restore newest first, in the row menu', async () => {
    const user = userEvent.setup();
    serve(
      [skill('r-scripting', { baam: summary('r-scripting') })],
      [
        status('r-scripting', {
          backups: [
            {
              name: 'r-scripting/20261101T000000Z-update',
              size: 2048,
              meta: {
                reason: 'update',
                from: { version: '1.0.0', sha256: null },
                to: { version: '1.1.0', sha256: null },
                registryId: 'r-scripting',
                routine: true,
                time: '2026-11-01T00:00:00Z',
              },
            },
            {
              name: 'r-scripting/20261201T000000Z-update',
              size: 4096,
              meta: {
                reason: 'update',
                from: { version: '1.1.0', sha256: null },
                to: { version: '1.2.0', sha256: null },
                registryId: 'r-scripting',
                routine: true,
                time: '2026-12-01T00:00:00Z',
              },
            },
          ],
        } as Partial<SkillUpdateStatus>),
      ]
    );
    mocks.restoreSkillBackup.mockResolvedValue({
      data: { overview: overview([status('r-scripting', { state: 'stopped' })]) },
    });
    mocks.setSkillUpdateSettings.mockResolvedValue({
      data: { overview: overview([status('r-scripting', { state: 'stopped' })]) },
    });
    render(<SkillsView />);
    await showLocal();
    const row = await rowOf('r-scripting');
    await user.click(
      within(row).getByRole('button', { name: SKILLS_COPY.moreActionsNamed('r-scripting') })
    );
    await screen.findByRole('menu');
    expect(screen.getByRole('menuitem', { name: SKILL_UPDATES_COPY.stop })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: SKILL_UPDATES_COPY.resume })).toBeNull();
    const restores = screen.getAllByTestId('skill-update-restore');
    expect(restores).toHaveLength(2);
    expect(restores[0]).toHaveTextContent('4 KB');
    expect(restores[1]).toHaveTextContent('2 KB');
    // A saved copy is a value, so it has no letter; everything else in the menu has one.
    const keys = menuKeys(screen.getByRole('menu'));
    expect(keys.filter(([, key]) => key === null).map(([label]) => label)).toEqual(
      restores.map((restore) => restore.textContent)
    );
    expect(new Map(keys).get(SKILL_UPDATES_COPY.checkNow)).toBe('K');
    expect(new Map(keys).get(SKILL_UPDATES_COPY.stop)).toBe('A');
    expect(new Map(keys).get(SKILL_UPDATES_COPY.deleteSaved)).toBe('S');
    await user.click(restores[0]);
    await waitFor(() =>
      expect(mocks.restoreSkillBackup).toHaveBeenCalledWith({
        body: { id: 'r-scripting', backup: 'r-scripting/20261201T000000Z-update' },
        ...PROOF,
      })
    );
    await waitFor(() =>
      expect(mocks.toastInfo).toHaveBeenCalledWith({
        title: 'r-scripting',
        msg: SKILL_UPDATES_COPY.restored,
      })
    );
  });

  it('deletes every saved copy from the row menu after a confirmation, with the proof', async () => {
    const user = userEvent.setup();
    const kept = {
      name: 'r-scripting/20261201T000000Z-update',
      size: 4096,
      meta: {
        reason: 'update',
        from: { version: '1.1.0', sha256: null },
        to: { version: '1.2.0', sha256: null },
        registryId: 'r-scripting',
        routine: true,
        time: '2026-12-01T00:00:00Z',
      },
    };
    serve(
      [skill('r-scripting', { baam: summary('r-scripting') })],
      [status('r-scripting', { backups: [kept] } as Partial<SkillUpdateStatus>)]
    );
    mocks.deleteSkillBackups.mockResolvedValue({
      data: { overview: overview([status('r-scripting')]) },
    });
    render(<SkillsView />);
    await showLocal();
    const row = await rowOf('r-scripting');
    await user.click(
      within(row).getByRole('button', { name: SKILLS_COPY.moreActionsNamed('r-scripting') })
    );
    await screen.findByRole('menu');
    await user.click(screen.getByTestId('skill-update-delete-saved'));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent(SKILL_UPDATES_COPY.deleteSavedMessage(1));
    expect(mocks.deleteSkillBackups).not.toHaveBeenCalled();
    await user.click(
      within(dialog).getByRole('button', { name: SKILL_UPDATES_COPY.deleteSavedConfirm })
    );
    await waitFor(() =>
      expect(mocks.deleteSkillBackups).toHaveBeenCalledWith({
        body: { id: 'r-scripting', backup: null },
        ...PROOF,
      })
    );
    await waitFor(() =>
      expect(mocks.toastInfo).toHaveBeenCalledWith({
        title: 'r-scripting',
        msg: SKILL_UPDATES_COPY.deletedSaved,
      })
    );
  });

  it('lists the saved copies of a removed skill, to put back or delete', async () => {
    const user = userEvent.setup();
    // Kept by updates before the skill was removed outside Biorouter.
    const older: BackupEntry = {
      name: 'old-skill/20261101T000000Z-update',
      size: 1024,
      meta: {
        reason: 'update',
        from: { version: '1.0.0', sha256: null },
        to: { version: '1.1.0', sha256: null },
        registryId: 'old-skill',
        routine: true,
        time: '2026-11-01T00:00:00Z',
      },
    };
    const newer: BackupEntry = {
      name: 'old-skill/20261201T000000Z-update',
      size: 2048,
      meta: { ...older.meta, time: '2026-12-01T00:00:00Z' },
    };
    const items = [
      status('r-scripting'),
      status('old-skill', {
        state: 'notListed',
        managed: false,
        backups: [older, newer],
      } as Partial<SkillUpdateStatus>),
    ];
    serve([skill('r-scripting', { baam: summary('r-scripting') })], items);
    // The catalog here never shows old-skill again, so its copies stay listed after Put back.
    mocks.restoreSkillBackup.mockResolvedValue({ data: { overview: overview(items) } });
    mocks.deleteSkillBackups.mockResolvedValue({
      data: { overview: overview([status('r-scripting')]) },
    });
    render(<SkillsView />);
    await showLocal();
    await rowOf('r-scripting');
    const strip = await screen.findByTestId('skill-leftover-copies');
    expect(strip).toHaveTextContent('old-skill');
    expect(strip).toHaveTextContent(SKILL_UPDATES_COPY.leftoverCount(2));
    await user.click(
      within(strip).getByRole('button', {
        name: SKILL_UPDATES_COPY.leftoverRestoreNamed('old-skill'),
      })
    );
    await waitFor(() =>
      expect(mocks.restoreSkillBackup).toHaveBeenCalledWith({
        body: { id: 'old-skill', backup: 'old-skill/20261201T000000Z-update' },
        ...PROOF,
      })
    );
    await user.click(
      within(await screen.findByTestId('skill-leftover-copies')).getByRole('button', {
        name: SKILL_UPDATES_COPY.leftoverDeleteNamed('old-skill'),
      })
    );
    const dialog = await screen.findByRole('dialog');
    await user.click(
      within(dialog).getByRole('button', { name: SKILL_UPDATES_COPY.deleteSavedConfirm })
    );
    await waitFor(() =>
      expect(mocks.deleteSkillBackups).toHaveBeenCalledWith({
        body: { id: 'old-skill', backup: null },
        ...PROOF,
      })
    );
  });

  it('updates only automatic tracked rows, leaving edited and stopped skills out of the request', async () => {
    const items = [
      status('clean', { state: 'updateListed' }),
      status('failed', { state: 'failed' }),
      status('edit', { state: 'changedLocally' }),
      status('held', { state: 'updateListed', updates: 'off' }),
      status('personal', { state: 'failed', managed: false }),
    ];
    serve(
      items.map((item) =>
        skill(item.installId, { baam: item.managed ? summary(item.installId) : null })
      ),
      items
    );
    mocks.checkSelectedSkillUpdates.mockResolvedValue({
      data: { overview: overview(items), report: { changed: [], failed: false } },
    });
    render(<SkillsView />);
    await userEvent.click(await screen.findByRole('button', { name: /Update all 2/ }));
    await waitFor(() =>
      expect(mocks.checkSelectedSkillUpdates).toHaveBeenCalledWith({
        ...PROOF,
        body: { ids: ['clean', 'failed'] },
      })
    );
    expect(mocks.applySkillUpdates).not.toHaveBeenCalled();
    expect(mocks.checkSkillUpdates).not.toHaveBeenCalled();
  });

  it('checks for updates from the page menu and says when nothing changed', async () => {
    const user = userEvent.setup();
    serve([skill('r-scripting', { baam: summary('r-scripting') })], [status('r-scripting')]);
    mocks.checkSkillUpdates.mockResolvedValue({
      data: {
        overview: overview([status('r-scripting')]),
        report: { source: 'live', acted: true, changed: [], failed: false, items: [] },
        deferred: false,
        reused: false,
      },
    });
    render(<SkillsView />);
    await showLocal();
    await rowOf('r-scripting');
    await user.click(screen.getByRole('button', { name: SKILL_UPDATES_COPY.pageMenu }));
    await user.click(await screen.findByRole('menuitem', { name: SKILL_UPDATES_COPY.checkAll }));
    await waitFor(() => expect(mocks.checkSkillUpdates).toHaveBeenCalledWith(PROOF));
    await waitFor(() =>
      expect(mocks.toastInfo).toHaveBeenCalledWith({
        title: SKILL_UPDATES_COPY.checkedTitle,
        msg: SKILL_UPDATES_COPY.checkedNothing,
      })
    );
  });
});
