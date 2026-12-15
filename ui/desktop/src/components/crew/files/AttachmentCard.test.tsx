import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewTransfer } from '../crewTransfers';
import { itemLabel, menuKeys } from '../test/menuKeys';
import { AttachmentCard, SAVE_PATIENCE_MS, type CrewBlob } from './AttachmentCard';
import { AttachmentIndexProvider } from './attachmentIndex';
import { cachedBlob, clearBlobCache } from './blobMetadataCache';
import { filesCopy } from './copy';
import { openFileWindow } from './fileWindows';
import { TRANSFER_PAUSED_POLL_MS, TRANSFER_POLL_MS } from './useCrewTransfers';

const mocks = vi.hoisted(() => ({
  crewRequest: vi.fn(),
  listTransfers: vi.fn(),
  beginTransfer: vi.fn(),
  pauseTransfer: vi.fn(),
  resumeTransfer: vi.fn(),
  forgetTransfer: vi.fn(),
  previewAttachment: vi.fn(),
}));

vi.mock('../crewApi', () => ({ crewRequest: mocks.crewRequest }));
vi.mock('../crewTransfers', () => ({
  listTransfers: mocks.listTransfers,
  beginTransfer: mocks.beginTransfer,
  pauseTransfer: mocks.pauseTransfer,
  resumeTransfer: mocks.resumeTransfer,
  forgetTransfer: mocks.forgetTransfer,
  previewAttachment: mocks.previewAttachment,
}));

const blob = (id: string, overrides: Partial<CrewBlob> = {}): CrewBlob => ({
  id,
  channel_id: 'channel-1',
  name: `${id}.csv`,
  size: 56_320,
  sha256: 'f'.repeat(64),
  complete: true,
  media_type: 'text/csv',
  ...overrides,
});

const download = (blobId: string, overrides: Partial<CrewTransfer> = {}): CrewTransfer => ({
  id: `download-${blobId}`,
  request_id: `request-${blobId}`,
  connection_id: 'connection-1',
  channel_id: 'channel-1',
  direction: 'download',
  name: `${blobId}.csv`,
  size: 1000,
  sha256: 'f'.repeat(64),
  offset: 250,
  blob_id: blobId,
  state: 'downloading',
  error: null,
  ...overrides,
});

function installBlobs(overrides: Record<string, Partial<CrewBlob>> = {}) {
  mocks.crewRequest.mockImplementation(
    async (_connection: string, method: string, params: { blob_id: string }) => {
      if (method !== 'blob.status') throw new Error(`unexpected ${method}`);
      return blob(params.blob_id, overrides[params.blob_id]);
    }
  );
}

describe('AttachmentCard', () => {
  beforeEach(() => {
    for (const mock of Object.values(mocks)) mock.mockReset();
    mocks.listTransfers.mockResolvedValue([]);
    installBlobs();
    clearBlobCache();
  });

  it('shows the name and a human size, never a byte count or an ID', async () => {
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    expect(await screen.findByText('counts.csv')).toBeInTheDocument();
    expect(screen.getByText('55 KB')).toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/56,?320/);
    expect(document.body.textContent).not.toContain('f'.repeat(64));
  });

  it('saves through the secure save dialog with the legacy download payload', async () => {
    mocks.beginTransfer.mockResolvedValue(null);
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Save counts.csv' }));
    expect(mocks.beginTransfer).toHaveBeenCalledWith({
      connection_id: 'connection-1',
      channel_id: 'channel-1',
      direction: 'download',
      blob_id: 'counts',
      suggestedName: 'counts.csv',
    });
  });

  it('offers Preview image for the image types the daemon previews, and only those', async () => {
    installBlobs({ photo: { media_type: 'image/png', name: 'gel.png' } });
    const { unmount } = render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    expect(screen.queryByRole('button', { name: /^Preview / })).toBeNull();
    unmount();

    render(<AttachmentCard connectionId="connection-1" blobId="photo" />);
    await screen.findByText('gel.png');
    expect(screen.getByRole('button', { name: 'Preview gel.png' })).toBeInTheDocument();
  });

  /** Opens the card's ⋯, then its "Copy for support" submenu, by keyboard as a person would. */
  async function openSupportMenu(user: ReturnType<typeof userEvent.setup>, name = 'counts.csv') {
    await user.click(screen.getByRole('button', { name: `More actions for ${name}` }));
    const support = await screen.findByRole('menuitem', { name: 'Copy for support' });
    act(() => support.focus());
    await user.keyboard('{ArrowRight}');
    return support;
  }

  it('keeps the file ID and the SHA-256 in “Copy for support”, and answers in the menu (Q3-26)', async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');

    // The menu is never one of IDs only: Save comes first, the IDs last and one step away.
    await user.click(screen.getByRole('button', { name: 'More actions for counts.csv' }));
    const menu = await screen.findByRole('menu');
    const top = Array.from(
      menu.querySelectorAll(':scope > [role="menuitem"], :scope > [role="separator"]')
    ).map((node) => (node.getAttribute('role') === 'separator' ? '—' : itemLabel(node)));
    expect(top).toEqual(['Save counts.csv…', '—', 'Copy for support']);
    expect(within(menu).queryByRole('menuitem', { name: 'Copy file ID' })).toBeNull();
    await user.keyboard('{Escape}');

    await openSupportMenu(user);
    await user.click(await screen.findByRole('menuitem', { name: 'Copy file ID' }));
    expect(writeText).toHaveBeenLastCalledWith('counts');
    // "Copied" on the item itself until the menu closes, and said aloud.
    expect(await screen.findByRole('menuitem', { name: 'Copied' })).toHaveAttribute(
      'data-crew-copy-state',
      'copied'
    );
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull(), { timeout: 2000 });
    expect(screen.getByText('Copied')).toBeInTheDocument();

    await openSupportMenu(user);
    const copySha = await screen.findByRole('menuitem', { name: 'Copy SHA-256' });
    expect(menuKeys(copySha.closest<HTMLElement>('[role="menu"]')!)).toEqual([
      ['Copy file ID', 'I'],
      ['Copy SHA-256', 'C'],
    ]);
    await user.click(copySha);
    expect(writeText).toHaveBeenLastCalledWith('f'.repeat(64));
  });

  it('saves from ⋯ too, through the same secure dialog', async () => {
    mocks.beginTransfer.mockResolvedValue(null);
    const user = userEvent.setup();
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await user.click(screen.getByRole('button', { name: 'More actions for counts.csv' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Save counts.csv…' }));
    expect(mocks.beginTransfer).toHaveBeenCalledWith(
      expect.objectContaining({ direction: 'download', blob_id: 'counts' })
    );
  });

  it('puts its controls in the Tab order only when told to (Q3-05)', async () => {
    installBlobs({ photo: { media_type: 'image/png', name: 'gel.png' } });
    const { rerender } = render(
      <AttachmentCard connectionId="connection-1" blobId="photo" tabIndex={-1} />
    );
    await screen.findByText('gel.png');
    const controls = () => [
      screen.getByRole('button', { name: 'Save gel.png' }),
      screen.getByRole('button', { name: 'Preview gel.png' }),
      screen.getByRole('button', { name: 'More actions for gel.png' }),
    ];
    expect(controls().map((control) => control.tabIndex)).toEqual([-1, -1, -1]);
    rerender(<AttachmentCard connectionId="connection-1" blobId="photo" tabIndex={0} />);
    expect(controls().map((control) => control.tabIndex)).toEqual([0, 0, 0]);
    // The Files tab passes none: ordinary Tab stops.
    rerender(<AttachmentCard connectionId="connection-1" blobId="photo" />);
    expect(controls().map((control) => control.tabIndex)).toEqual([0, 0, 0]);
  });

  describe('two files with the same name (Q3-13)', () => {
    const today = new Date();
    const at = (hour: number, minute: number, second = 0) =>
      new Date(
        today.getFullYear(),
        today.getMonth(),
        today.getDate(),
        hour,
        minute,
        second
      ).getTime();

    it('names each card’s controls and meta with its own post time', async () => {
      installBlobs({
        first: { name: 'gina-assay.csv', size: 100 },
        second: { name: 'gina-assay.csv', size: 100 },
        other: { name: 'plate.csv', size: 100 },
      });
      render(
        <AttachmentIndexProvider>
          <AttachmentCard connectionId="connection-1" blobId="first" postedAt={at(18, 54)} />
          <AttachmentCard connectionId="connection-1" blobId="second" postedAt={at(18, 56)} />
          <AttachmentCard connectionId="connection-1" blobId="other" postedAt={at(18, 57)} />
        </AttachmentIndexProvider>
      );
      expect(
        await screen.findByRole('button', { name: 'Save gina-assay.csv, 6:54 PM' })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: 'Save gina-assay.csv, 6:56 PM' })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: 'More actions for gina-assay.csv, 6:54 PM' })
      ).toBeInTheDocument();
      expect(screen.getByText('100 bytes · 6:54 PM')).toBeInTheDocument();
      expect(screen.getByText('100 bytes · 6:56 PM')).toBeInTheDocument();
      // A name of its own keeps its plain controls and meta.
      expect(screen.getByRole('button', { name: 'Save plate.csv' })).toBeInTheDocument();
      expect(screen.getByText('100 bytes')).toBeInTheDocument();
    });

    it('counts them when even the times read the same, and forgets a card that leaves', async () => {
      installBlobs({
        first: { name: 'gina-assay.csv' },
        second: { name: 'gina-assay.csv' },
      });
      const { rerender } = render(
        <AttachmentIndexProvider>
          <AttachmentCard connectionId="connection-1" blobId="first" postedAt={at(18, 54, 1)} />
          <AttachmentCard connectionId="connection-1" blobId="second" postedAt={at(18, 54, 40)} />
        </AttachmentIndexProvider>
      );
      expect(
        await screen.findByRole('button', { name: 'Save gina-assay.csv, 6:54 PM, 1 of 2' })
      ).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: 'Save gina-assay.csv, 6:54 PM, 2 of 2' })
      ).toBeInTheDocument();
      rerender(
        <AttachmentIndexProvider>
          <AttachmentCard connectionId="connection-1" blobId="first" postedAt={at(18, 54, 1)} />
        </AttachmentIndexProvider>
      );
      expect(
        await screen.findByRole('button', { name: 'Save gina-assay.csv' })
      ).toBeInTheDocument();
    });
  });

  it('draws download progress along the bottom edge and offers Pause while it moves', async () => {
    mocks.listTransfers.mockResolvedValue([download('counts')]);
    mocks.pauseTransfer.mockResolvedValue({});
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    const bar = await screen.findByRole('progressbar', { name: 'counts.csv: Downloading 25%' });
    expect(bar).toHaveAttribute('aria-valuenow', '25');
    expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeDisabled();

    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'More actions for counts.csv' }));
    const menu = await screen.findByRole('menu');
    expect(within(menu).queryByRole('menuitem', { name: /Remove from list/ })).toBeNull();
    expect(menuKeys(menu)).toEqual([
      ['Save counts.csv…', 'S'],
      ['Pause', 'P'],
      ['Copy for support', 'O'],
    ]);
    await user.click(within(menu).getByRole('menuitem', { name: 'Pause' }));
    expect(mocks.pauseTransfer).toHaveBeenCalledWith('download-counts');
  });

  it('offers Resume… and Remove from list for a paused download', async () => {
    mocks.listTransfers.mockResolvedValue([download('counts', { state: 'needs_file_selection' })]);
    mocks.forgetTransfer.mockResolvedValue(null);
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    expect(await screen.findByText('55 KB · Paused')).toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'More actions for counts.csv' }));
    const menu = await screen.findByRole('menu');
    expect(within(menu).getByRole('menuitem', { name: /Resume…/ })).toBeInTheDocument();
    const remove = within(menu).getByRole('menuitem', { name: /Remove from list/ });
    expect(remove).toHaveAccessibleDescription(
      'Removes the record on this computer. Shared files and saved downloads stay.'
    );
    expect(menuKeys(menu).map(([, key]) => key)).toEqual(['S', 'P', 'Backspace', 'O']);
    await user.click(remove);
    expect(mocks.forgetTransfer).toHaveBeenCalledWith('download-counts');
  });

  describe('a card that mounts again (Q4-17)', () => {
    it('starts from the file’s kept name and size, never a nameless “Attachment”', async () => {
      const first = render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
      await screen.findByText('counts.csv');
      first.unmount();
      // The next answer is slow: the card must not wait for it to be named.
      mocks.crewRequest.mockImplementation(() => new Promise(() => {}));
      render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
      expect(screen.getByText('counts.csv')).toBeInTheDocument();
      expect(screen.getByText('55 KB')).toBeInTheDocument();
      expect(screen.queryByText(filesCopy.attachment)).toBeNull();
      expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeEnabled();
      // It still asks: the kept answer decides only what is drawn meanwhile.
      expect(mocks.crewRequest).toHaveBeenCalledWith('connection-1', 'blob.status', {
        blob_id: 'counts',
      });
    });

    it('keeps no unfinished file, and never another connection’s answer', async () => {
      installBlobs({ partial: { complete: false } });
      const first = render(
        <>
          <AttachmentCard connectionId="connection-1" blobId="partial" />
          <AttachmentCard connectionId="connection-1" blobId="counts" />
        </>
      );
      await screen.findByText('partial.csv');
      await screen.findByText('counts.csv');
      first.unmount();
      mocks.crewRequest.mockImplementation(() => new Promise(() => {}));
      render(
        <>
          <AttachmentCard connectionId="connection-1" blobId="partial" />
          <AttachmentCard connectionId="connection-2" blobId="counts" />
        </>
      );
      expect(screen.queryByText('partial.csv')).toBeNull();
      expect(screen.queryByText('counts.csv')).toBeNull();
      expect(screen.getAllByText(filesCopy.attachment)).toHaveLength(2);
    });

    it('drops the kept answer when asking again fails', async () => {
      const first = render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
      await screen.findByText('counts.csv');
      first.unmount();
      mocks.crewRequest.mockRejectedValue(new Error('Not a member of this channel.'));
      const second = render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
      expect(await screen.findByText('Not a member of this channel.')).toBeInTheDocument();
      expect(screen.queryByText('counts.csv')).toBeNull();
      expect(screen.getByRole('button', { name: `Save ${filesCopy.attachment}` })).toBeDisabled();
      second.unmount();
      expect(cachedBlob('connection-1', 'counts')).toBeNull();
    });
  });

  it('draws a file in a post on its way as its row, the same height, with no controls (Q4-19)', async () => {
    mocks.crewRequest.mockImplementation(() => new Promise(() => {}));
    const { container, rerender } = render(
      <AttachmentCard connectionId="connection-1" blobId="fresh" sending fallbackName="plate.csv" />
    );
    // Named from the draft until its own answer comes.
    expect(screen.getByText('plate.csv')).toBeInTheDocument();
    expect(screen.queryByRole('button')).toBeNull();
    const card = container.querySelector('.crew-attachment-card') as HTMLElement;
    expect(card).toHaveAttribute('data-sending', 'true');
    expect(card.querySelector('.crew-attachment-row')).not.toBeNull();

    installBlobs();
    rerender(<AttachmentCard connectionId="connection-1" blobId="fresh2" sending />);
    expect(await screen.findByText('fresh2.csv')).toBeInTheDocument();
    expect(screen.getByText('55 KB')).toBeInTheDocument();
    // Its answer is kept, so the posted card that replaces it starts named.
    expect(cachedBlob('connection-1', 'fresh2')?.name).toBe('fresh2.csv');
  });

  it('shows an action failure once, in the card', async () => {
    mocks.beginTransfer.mockRejectedValue(new Error('The daemon refused this file selection.'));
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Save counts.csv' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'The daemon refused this file selection.'
    );
    expect(screen.getAllByRole('alert')).toHaveLength(1);
  });
});

describe('a Save that another window is in the way of (FILES-F2, FILES-F6)', () => {
  beforeEach(() => {
    for (const mock of Object.values(mocks)) mock.mockReset();
    mocks.listTransfers.mockResolvedValue([]);
    installBlobs();
    clearBlobCache();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('shows the refusal as one plain sentence, without Electron’s wrapper, and offers Save again', async () => {
    mocks.beginTransfer.mockRejectedValue(
      new Error(
        "Error invoking remote method 'crew:select-transfer-file': Error: Finish the open Save or Open window first."
      )
    );
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Save counts.csv' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /^Finish the open Save or Open window first\.$/
    );
    expect(document.body.textContent).not.toContain('Error invoking remote method');
    expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeEnabled();
  });

  /**
   * FILES2-N5: the note stayed after the Save sheet it named had closed, and after later saves
   * worked, until this card was used again.
   */
  it('lets “Finish the open … first.” go once the window it names has closed', async () => {
    const close = openFileWindow(); // Another card's Save sheet is open.
    mocks.beginTransfer.mockRejectedValue(new Error('Finish the open Save or Open window first.'));
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Save counts.csv' }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Finish the open Save or Open window first.'
    );
    act(() => close());
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });

  it('keeps any other refusal when a file window closes', async () => {
    const close = openFileWindow();
    mocks.beginTransfer.mockRejectedValue(new Error('The daemon refused this file selection.'));
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Save counts.csv' }));
    await screen.findByRole('alert');
    act(() => close());
    expect(screen.getByRole('alert')).toHaveTextContent('The daemon refused this file selection.');
  });

  it('offers Save again after a window that never answers, and ignores that window’s late answer', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let late: (reason: unknown) => void = () => undefined;
    mocks.beginTransfer.mockImplementationOnce(
      () => new Promise((_resolve, reject) => (late = reject))
    );
    render(<AttachmentCard connectionId="connection-1" blobId="counts" />);
    await screen.findByText('counts.csv');
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await user.click(screen.getByRole('button', { name: 'Save counts.csv' }));
    expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeDisabled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SAVE_PATIENCE_MS);
    });
    expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeEnabled();
    // A second Save runs as its own action; the first one's answer, when it finally comes,
    // changes nothing.
    mocks.beginTransfer.mockImplementationOnce(() => new Promise(() => {}));
    await user.click(screen.getByRole('button', { name: 'Save counts.csv' }));
    await act(async () => late(new Error('stale')));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByRole('button', { name: 'Save counts.csv' })).toBeDisabled();
  });
});

describe('the one transfers poller (L13)', () => {
  beforeEach(() => {
    for (const mock of Object.values(mocks)) mock.mockReset();
    installBlobs();
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  const cards = (ids: string[]) => (
    <>
      {ids.map((id) => (
        <AttachmentCard key={id} connectionId="connection-1" blobId={id} />
      ))}
    </>
  );
  const flush = () => act(async () => undefined);
  const tick = () =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(TRANSFER_POLL_MS);
    });

  it('lists once for any number of cards, and polls every 2s only while something moves', async () => {
    let transfers: CrewTransfer[] = [download('a')];
    mocks.listTransfers.mockImplementation(async () => transfers);
    const { unmount } = render(cards(['a', 'b', 'c', 'd', 'e']));
    await flush();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(1);
    expect(mocks.listTransfers).toHaveBeenCalledWith('connection-1');

    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(3);

    transfers = [download('a', { state: 'completed', offset: 1000 })];
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(4);
    await tick();
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(4);

    unmount();
  });

  it('does not poll at all while every transfer is at rest', async () => {
    mocks.listTransfers.mockResolvedValue([download('a', { state: 'completed' })]);
    render(cards(['a', 'b']));
    await flush();
    await tick();
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(1);
  });

  it('keeps asking, slowly, while a transfer is paused, so a resume from the command line shows (R-8)', async () => {
    const paused = download('a', {
      state: 'needs_file_selection',
      error: 'Transfer paused. Reselect the original local file or destination to resume.',
    });
    let transfers: CrewTransfer[] = [paused];
    mocks.listTransfers.mockImplementation(async () => transfers);
    render(cards(['a']));
    await flush();
    expect(screen.getByText(/Paused/)).toBeInTheDocument();
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(1);
    // `biorouter crew files resume` on this computer, which nothing here hears.
    transfers = [download('a', { offset: 600 })];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(TRANSFER_PAUSED_POLL_MS - TRANSFER_POLL_MS);
    });
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '60');
  });

  it('asks again when the window comes back to the front, and not while it is hidden', async () => {
    mocks.listTransfers.mockResolvedValue([download('a', { state: 'completed' })]);
    const { unmount } = render(cards(['a']));
    await flush();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(1);
    await act(async () => {
      window.dispatchEvent(new Event('focus'));
    });
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
    visibility.mockRestore();
    unmount();
    // No card left: nothing listens any more.
    await act(async () => {
      window.dispatchEvent(new Event('focus'));
    });
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
  });

  it('stops polling when the last card leaves, and lists afresh for the next one', async () => {
    mocks.listTransfers.mockResolvedValue([download('a')]);
    const first = render(cards(['a']));
    await flush();
    first.unmount();
    await tick();
    await tick();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(1);

    render(cards(['a']));
    await flush();
    expect(mocks.listTransfers).toHaveBeenCalledTimes(2);
  });

  it('reads an answer that is not a list as a failed list, never as a crash', async () => {
    mocks.listTransfers.mockResolvedValue(undefined);
    render(cards(['a']));
    await flush();
    await flush();
    expect(screen.getByText('a.csv')).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).toBeNull();
  });

  it('keeps the last records and keeps trying after a failed list while a transfer moved', async () => {
    mocks.listTransfers.mockResolvedValueOnce([download('a')]);
    mocks.listTransfers.mockRejectedValueOnce(new Error('daemon restarting'));
    mocks.listTransfers.mockResolvedValue([download('a', { offset: 900 })]);
    render(cards(['a']));
    await flush();
    await flush();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '25');
    await tick();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '25');
    await tick();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '90');
  });
});
