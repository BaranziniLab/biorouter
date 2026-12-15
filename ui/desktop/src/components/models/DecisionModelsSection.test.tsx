/**
 * The Decision models section's Clef rows (models page design, PR 6). A Clef model on the bundled
 * Llama Server has a row whether or not it is downloaded: one that is not offers Download naming
 * its size, with its fit for this computer; one that is says it reads images and keeps Delete
 * (after a confirmation) and, when its files do not match their published digests, Download again
 * in its `⋯` menu. Other decision models keep their rows as they were.
 */
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ModelRow } from '../../api';
import DecisionModelsSection from './DecisionModelsSection';
import { decisionModelsCopy } from './copy';
import { menuKeys } from '../../test/menuKeys';

const CLEF_ENTRY = {
  name: 'clef-27b',
  displayName: 'Clef 27B',
  downloadSize: '20.2 GB',
  readsImages: true,
  files: 'downloaded',
  suitabilityStatus: 'suitable',
  suitabilityMessage: 'Fits this computer.',
  fileWarning: null as string | null,
};

const FLASH_ENTRY = {
  name: 'clef-flash-9b',
  displayName: 'Clef-Flash 9B',
  downloadSize: '7.4 GB',
  readsImages: true,
  files: 'not_downloaded',
  suitabilityStatus: 'suitable',
  suitabilityMessage: 'Fits this computer.',
  fileWarning: null as string | null,
};

const mocks = vi.hoisted(() => ({
  llamacppDelete: vi.fn(),
  startDecisionInstall: vi.fn(),
  refresh: vi.fn(),
  applyStatus: vi.fn(),
  toastError: vi.fn(),
  catalog: [] as unknown[],
  sidecarState: 'stopped',
}));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  llamacppDelete: mocks.llamacppDelete,
}));
vi.mock('../../toasts', () => ({ toastService: { error: mocks.toastError } }));
vi.mock('../../utils/sessionDecisions', () => ({
  startDecisionInstall: mocks.startDecisionInstall,
}));
vi.mock('../decisions/DecisionModelInstall', () => ({
  DecisionModelInstall: () => <div>DECISION-INSTALL</div>,
}));
vi.mock('../settings/models/llamaServerStore', () => ({
  useLlamaServer: () => ({
    status: {
      decision: { sidecar: { state: mocks.sidecarState }, catalog: mocks.catalog },
    },
    operation: null,
    lastError: null,
  }),
  llamaServerStore: { refresh: mocks.refresh, applyStatus: mocks.applyStatus },
}));

function row(provider: string, model: string, display_name: string): ModelRow {
  return {
    id: `decision/${provider}/${model}`,
    display_name,
    local: provider !== 'baseten_decision',
    state: 'not_checked',
    tier: provider === 'baseten_decision' ? 'public' : 'private',
    target: { kind: 'decision', provider, model },
  };
}

const CLEF = row('llamacpp_decision', 'clef-27b', 'Clef 27B');
const OLLAMA = row('ollama_decision', 'tev1:0.8b', 'tev1:0.8b');

function setCatalog(...entries: object[]) {
  mocks.catalog.splice(0, mocks.catalog.length, ...entries);
}

function renderSection(onInstalled = vi.fn(), rows: ModelRow[] = [CLEF, OLLAMA]) {
  render(
    <DecisionModelsSection
      rows={rows}
      progressFor={() => undefined}
      onCheck={vi.fn()}
      confirming={null}
      onConfirm={vi.fn()}
      onCancelConfirm={vi.fn()}
      onInstalled={onInstalled}
    />
  );
  return onInstalled;
}

/** Open a Clef row's `⋯` menu. */
async function openMenu(user: ReturnType<typeof userEvent.setup>, name: string) {
  await user.click(screen.getByRole('button', { name: decisionModelsCopy.more(name) }));
}

beforeEach(() => {
  setCatalog({ ...CLEF_ENTRY }, { ...FLASH_ENTRY });
  mocks.sidecarState = 'stopped';
  mocks.llamacppDelete.mockReset();
  mocks.startDecisionInstall.mockReset();
  mocks.refresh.mockReset().mockResolvedValue({});
  mocks.applyStatus.mockReset();
  mocks.toastError.mockReset();
});

describe('DecisionModelsSection', () => {
  it('says a Clef model reads images and gives only its row a menu with Delete', async () => {
    const user = userEvent.setup();
    renderSection();
    expect(screen.getByTestId(`model-row-note-${CLEF.id}`)).toHaveTextContent(
      decisionModelsCopy.readsImages
    );
    expect(screen.queryByTestId(`model-row-note-${OLLAMA.id}`)).toBeNull();
    expect(screen.queryByRole('button', { name: decisionModelsCopy.more('tev1:0.8b') })).toBeNull();
    await openMenu(user, 'Clef 27B');
    expect(await screen.findByRole('menuitem', { name: decisionModelsCopy.delete })).toBeVisible();
    // Files that match (or were never found not to) offer no Download again.
    expect(screen.queryByRole('menuitem', { name: decisionModelsCopy.downloadAgain })).toBeNull();
    expect(screen.queryByTestId(`model-row-file-warning-${CLEF.id}`)).toBeNull();
    // The rows read what Llama Server says of each Clef model.
    await waitFor(() => expect(mocks.refresh).toHaveBeenCalled());
  });

  it('deletes only after the confirmation, then reads the rows again', async () => {
    const user = userEvent.setup();
    mocks.llamacppDelete.mockResolvedValue({ data: { status: { catalog: [] } } });
    const onInstalled = renderSection();
    await openMenu(user, 'Clef 27B');
    await user.click(await screen.findByRole('menuitem', { name: decisionModelsCopy.delete }));
    expect(mocks.llamacppDelete).not.toHaveBeenCalled();
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent(
      'Clef 27B’s files, about 20.2 GB, are deleted. Download on its row gets them again.'
    );
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() =>
      expect(mocks.llamacppDelete).toHaveBeenCalledWith({
        body: { model: 'clef-27b' },
        throwOnError: true,
      })
    );
    await waitFor(() => expect(onInstalled).toHaveBeenCalled());
    expect(mocks.applyStatus).toHaveBeenCalledWith({ catalog: [] });
  });

  it('says why when the delete fails', async () => {
    const user = userEvent.setup();
    mocks.llamacppDelete.mockRejectedValue(new Error('busy'));
    renderSection();
    await openMenu(user, 'Clef 27B');
    await user.click(await screen.findByRole('menuitem', { name: decisionModelsCopy.delete }));
    await user.click(
      within(await screen.findByRole('dialog')).getByRole('button', { name: 'Delete' })
    );
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(
        expect.objectContaining({ title: decisionModelsCopy.deleteFailed })
      )
    );
  });

  it('says when its files do not match, and Download again replaces them', async () => {
    const user = userEvent.setup();
    const sentence =
      'Clef-Q4_K_M.gguf does not match the published file, so Biorouter will not use it.';
    setCatalog({ ...CLEF_ENTRY, fileWarning: sentence }, { ...FLASH_ENTRY });
    mocks.llamacppDelete.mockResolvedValue({ data: { status: { catalog: [] } } });
    mocks.startDecisionInstall.mockResolvedValue({ offers: [], job: null });
    const onInstalled = renderSection();
    expect(screen.getByTestId(`model-row-file-warning-${CLEF.id}`)).toHaveTextContent(
      decisionModelsCopy.fileMismatch
    );
    // The daemon's own sentence sits behind the InfoTip, named for the model.
    expect(
      within(screen.getByTestId(`model-row-file-warning-${CLEF.id}`)).getByRole('button', {
        name: 'About Clef 27B',
      })
    ).toBeInTheDocument();
    expect(screen.queryByTestId('models-decision-install-panel')).toBeNull();
    await openMenu(user, 'Clef 27B');
    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      [decisionModelsCopy.downloadAgain, 'D'],
      [decisionModelsCopy.delete, 'Backspace'],
    ]);
    await user.click(
      await screen.findByRole('menuitem', { name: decisionModelsCopy.downloadAgain })
    );
    await waitFor(() => expect(mocks.startDecisionInstall).toHaveBeenCalledWith('clef-27b'));
    expect(mocks.llamacppDelete).toHaveBeenCalledWith({
      body: { model: 'clef-27b' },
      throwOnError: true,
    });
    expect(mocks.llamacppDelete.mock.invocationCallOrder[0]).toBeLessThan(
      mocks.startDecisionInstall.mock.invocationCallOrder[0]
    );
    expect(onInstalled).toHaveBeenCalled();
    // The install panel opens on the download it started.
    expect(await screen.findByTestId('models-decision-install-panel')).toHaveTextContent(
      'DECISION-INSTALL'
    );
  });

  it('says why when Download again fails', async () => {
    const user = userEvent.setup();
    setCatalog({ ...CLEF_ENTRY, fileWarning: 'differs' }, { ...FLASH_ENTRY });
    mocks.llamacppDelete.mockResolvedValue({ data: { status: { catalog: [] } } });
    mocks.startDecisionInstall.mockRejectedValue(new Error('another install is running'));
    renderSection();
    await openMenu(user, 'Clef 27B');
    await user.click(
      await screen.findByRole('menuitem', { name: decisionModelsCopy.downloadAgain })
    );
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(
        expect.objectContaining({ title: decisionModelsCopy.downloadAgainFailed })
      )
    );
    expect(screen.queryByTestId('models-decision-install-panel')).toBeNull();
  });

  it('gives a Clef model that is not downloaded a row with Download naming its size', async () => {
    const user = userEvent.setup();
    mocks.startDecisionInstall.mockResolvedValue({ offers: [], job: null });
    renderSection();
    const flash = screen.getByTestId('model-row-clef/clef-flash-9b');
    expect(flash).toHaveTextContent('Clef-Flash 9B');
    // One muted line says both.
    expect(screen.getByTestId('model-row-note-clef/clef-flash-9b')).toHaveTextContent(
      'Not downloaded · Reads images'
    );
    // A model that fits says so in its InfoTip, never as a visible line.
    expect(within(flash).getByRole('button', { name: 'About Clef-Flash 9B' })).toBeVisible();
    expect(screen.queryByTestId('model-row-fit-clef/clef-flash-9b')).toBeNull();
    // Clef 27B is downloaded, so it has its status row and no Download.
    expect(screen.queryByTestId('model-row-clef/clef-27b')).toBeNull();
    const button = within(flash).getByRole('button', {
      name: 'Download Clef-Flash 9B, about 7.4 GB',
    });
    expect(button).toHaveTextContent('Download (7.4 GB)');
    await user.click(button);
    await waitFor(() => expect(mocks.startDecisionInstall).toHaveBeenCalledWith('clef-flash-9b'));
    expect(await screen.findByTestId('models-decision-install-panel')).toHaveTextContent(
      'DECISION-INSTALL'
    );
  });

  it('shows the fit as a line when the model hardly fits, and says why a download failed', async () => {
    const user = userEvent.setup();
    setCatalog(
      { ...CLEF_ENTRY },
      {
        ...FLASH_ENTRY,
        files: 'partial',
        suitabilityStatus: 'below_minimum',
        suitabilityMessage: 'Needs 16 GiB; this computer has 8 GiB.',
      }
    );
    mocks.startDecisionInstall.mockRejectedValue(new Error('llama-server binary not found'));
    renderSection();
    expect(screen.getByTestId('model-row-fit-clef/clef-flash-9b')).toHaveTextContent(
      'Needs 16 GiB; this computer has 8 GiB.'
    );
    const flash = screen.getByTestId('model-row-clef/clef-flash-9b');
    expect(flash).toHaveTextContent(decisionModelsCopy.partlyDownloaded);
    expect(within(flash).queryByRole('button', { name: 'About Clef-Flash 9B' })).toBeNull();
    await user.click(
      within(flash).getByRole('button', { name: 'Download Clef-Flash 9B, about 7.4 GB' })
    );
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(
        expect.objectContaining({ title: decisionModelsCopy.downloadFailed })
      )
    );
  });

  it('offers no Download where this computer has no Llama Server', () => {
    mocks.sidecarState = 'no_binary';
    renderSection(vi.fn(), [OLLAMA]);
    expect(screen.queryByTestId('model-row-clef/clef-flash-9b')).toBeNull();
    expect(screen.queryByTestId('model-row-clef/clef-27b')).toBeNull();
    expect(screen.getByTestId(`model-row-${OLLAMA.id}`)).toBeInTheDocument();
  });
});
