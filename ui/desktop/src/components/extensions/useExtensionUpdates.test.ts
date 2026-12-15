import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ExtensionUpdateEvent, ExtensionUpdateRow } from '../../utils/extensionUpdater';
import { useExtensionUpdates } from './useExtensionUpdates';

const mocks = vi.hoisted(() => ({
  extensionsList: [],
  getExtensions: vi.fn(async () => []),
  toastError: vi.fn(),
  refreshSkillCatalog: vi.fn(async () => ({})),
}));
vi.mock('../ConfigContext', () => ({ useConfig: () => mocks }));
vi.mock('../../api', () => ({ refreshSkillCatalog: mocks.refreshSkillCatalog }));
vi.mock('../../toasts', () => ({ toastError: mocks.toastError }));

const row: ExtensionUpdateRow = {
  key: 'release',
  name: 'example',
  folderName: 'example',
  version: '1.0.0',
};
const held = { ...row, updateVersion: '2.0.0', held: true, heldId: 'review' };

function setup(initial: ExtensionUpdateRow[]) {
  const read = vi.fn<() => Promise<ExtensionUpdateRow[]>>().mockResolvedValue(initial);
  let emit: (event: ExtensionUpdateEvent) => void = () => {};
  const dispose = vi.fn();
  const subscribe = vi.fn((callback: typeof emit) => {
    emit = callback;
    return dispose;
  });
  vi.stubGlobal('electron', { extensionUpdateInventory: read, onExtensionUpdateEvent: subscribe });
  const hook = renderHook(useExtensionUpdates);
  return { ...hook, read, emit, subscribe, dispose };
}

describe('installed extension state after updater notices', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  it('reads holds and failures without all-done and leaves reporting to the shell', async () => {
    const { result, read, emit, subscribe, unmount, dispose } = setup([row]);
    await waitFor(() => expect(result.current.inventory).toEqual([row]));
    read.mockResolvedValueOnce([held]);
    await act(async () => emit({ type: 'update-held', heldId: 'review' }));
    expect(result.current.inventory).toEqual([held]);
    read.mockResolvedValueOnce([row]);
    await act(async () => emit({ type: 'update-error', error: 'Release changed' }));
    expect(result.current.inventory).toEqual([row]);
    expect(read).toHaveBeenCalledTimes(3);
    expect(mocks.toastError).not.toHaveBeenCalled();
    expect(mocks.getExtensions).not.toHaveBeenCalled();
    expect(subscribe).toHaveBeenCalledTimes(1);
    unmount();
    expect(dispose).toHaveBeenCalledTimes(1);
  });

  it('keeps the restored retry offer when a superseded inventory read lands late', async () => {
    const { result, read, emit } = setup([row]);
    await waitFor(() => expect(result.current.inventory).toEqual([row]));
    let finish!: (rows: ExtensionUpdateRow[]) => void;
    const slow = new Promise<ExtensionUpdateRow[]>((resolve) => {
      finish = resolve;
    });
    read.mockReturnValueOnce(slow).mockResolvedValueOnce([held]);
    act(() => emit({ type: 'update-held', heldId: 'review' }));
    await act(async () => emit({ type: 'update-error', error: 'Install failed' }));
    expect(result.current.inventory).toEqual([held]);
    await act(async () => {
      finish([row]);
      await slow;
    });
    expect(result.current.inventory).toEqual([held]);
    expect(mocks.toastError).not.toHaveBeenCalled();
  });

  it('is ready once the first read settles, read or failed, and stays ready', async () => {
    const { result, read, emit } = setup([row]);
    expect(result.current.ready).toBe(false);
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.inventory).toEqual([row]);
    read.mockReturnValueOnce(new Promise(() => {}));
    act(() => emit({ type: 'update-held', heldId: 'review' }));
    expect(result.current.ready).toBe(true);

    vi.stubGlobal('electron', {
      extensionUpdateInventory: vi.fn().mockRejectedValue(new Error('unreadable')),
    });
    const failed = renderHook(useExtensionUpdates);
    expect(failed.result.current.ready).toBe(false);
    await waitFor(() => expect(failed.result.current.ready).toBe(true));
    expect(failed.result.current.status).toBe('Could not read installed extension versions.');
  });

  it('is not ready on a read that a newer one replaced', async () => {
    const { result, read, emit } = setup([row]);
    let finish!: (rows: ExtensionUpdateRow[]) => void;
    read.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    act(() => emit({ type: 'update-held', heldId: 'review' }));
    await act(async () => {});
    expect(result.current.ready).toBe(false);
    await act(async () => finish([held]));
    expect(result.current.ready).toBe(true);
    expect(result.current.inventory).toEqual([held]);
  });

  it('is ready at once where there is no inventory to read', () => {
    vi.stubGlobal('electron', {});
    expect(renderHook(useExtensionUpdates).result.current.ready).toBe(true);
  });
});
