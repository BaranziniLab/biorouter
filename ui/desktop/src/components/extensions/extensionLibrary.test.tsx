import { afterEach, describe, expect, it, vi } from 'vitest';
import { toastWarning } from '../../toasts';
import { FALLBACK_REGISTRY } from '../baam/registry';
import type { FixedExtensionEntry } from '../ConfigContext';
import type { ExtensionUpdateRow } from '../../utils/extensionUpdater';
import { bundleListing, extensionItemId, extensionLibrary } from './extensionLibrary';

vi.mock('../../toasts', async (original) => ({
  ...(await original<typeof import('../../toasts')>()),
  toastWarning: vi.fn(),
}));

const listing = FALLBACK_REGISTRY.extensions.find((item) => item.id === 'gptr')!;
const registry = { ...FALLBACK_REGISTRY, extensions: [listing] };
const extension: FixedExtensionEntry = {
  name: 'gptr',
  type: 'stdio',
  cmd: 'uv',
  args: ['run', '--directory', '/config/extensions/gptr', 'gptr'],
  enabled: false,
  removalId: 'gptragent',
  description: 'R tools',
};
const row: ExtensionUpdateRow = {
  name: 'gptragent',
  folderName: 'gptr',
  entryPoint: 'gptr',
  repository: listing.github,
  key: 'selected-release',
  version: '1.4.0',
  updateVersion: '1.5.0',
};

function makeItems(entries: FixedExtensionEntry[], inventory: ExtensionUpdateRow[]) {
  const onRemove = vi.fn();
  const run = vi.fn();
  const install = vi.fn();
  const result = extensionLibrary(
    {
      extensions: entries,
      defaultProvider: null,
      credits: null,
      dialogs: <></>,
      onConfigure: vi.fn(),
      onRemove,
      onToggle: vi.fn(),
    },
    { inventory, status: '', busy: false, refresh: vi.fn(), run },
    registry,
    install,
    new Map()
  );
  return { ...result, onRemove, run, install };
}

describe('extension library', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('separates the exact selector from an aliased marketplace listing and preserves the off state', () => {
    const { items, onRemove } = makeItems([extension], [row]);
    const [owned, market] = items;
    expect(owned).toMatchObject({
      source: 'installed',
      id: 'local:gptragent',
      registryId: 'gptr',
      enabled: false,
    });
    expect(market.installed).toBe(true);
    const remove = owned.menu?.find(
      (item) => item.kind !== 'separator' && item.label === 'Remove…'
    );
    if (remove && remove.kind !== 'separator' && remove.kind !== 'label') remove.onSelect();
    expect(onRemove).toHaveBeenCalledWith(extension);
    expect(extensionItemId({ ...extension, removalId: 'gptr' })).not.toEqual(owned.id);
  });

  it('never infers an installation from a matching name or unrelated launch', () => {
    for (const other of [
      { ...row, repository: 'https://github.com/example/other' },
      { ...row, entryPoint: 'other' },
      { ...row, folderName: 'other' },
    ]) {
      expect(bundleListing(extension, [other], registry, new Map()).entry).toBeUndefined();
    }
    const { items, install } = makeItems([{ ...extension, cmd: 'other' }], [row]);
    expect(items[0].source).toBe('personal');
    expect(items[1].installed).toBe(false);
    items[1].primary?.onSelect();
    expect(install).not.toHaveBeenCalled();
  });

  it('applies only exact pending release keys and excludes held and failed rows', () => {
    vi.stubGlobal('electron', { applyExtensionUpdates: vi.fn() });
    const { items, updateKeys, run } = makeItems([extension], [row]);
    expect(updateKeys).toEqual([row.key]);
    items[0].primary?.onSelect();
    expect(run).toHaveBeenCalledWith([row.key]);
    for (const restricted of [
      { ...row, held: true },
      { ...row, checkFailed: true },
    ]) {
      const state = makeItems([extension], [restricted]);
      expect(state.updateKeys).toEqual([]);
      expect(state.items[0].primary).toBeUndefined();
      expect(state.items[0].notice).toBeTruthy();
    }
  });

  it('reopens the held release warning without accepting it on behalf of the person', async () => {
    const accept = vi.fn();
    vi.stubGlobal('electron', {
      acceptUnpinnedExtensionUpdate: accept,
      applyExtensionUpdates: vi.fn(),
    });
    const { items, updateKeys } = makeItems(
      [extension],
      [{ ...row, held: true, heldId: 'pending-review' }]
    );
    expect(updateKeys).toEqual([]);
    expect(items[0].primary?.label).toBe('Review update…');
    items[0].primary?.onSelect();
    expect(accept).not.toHaveBeenCalled();
    const notice = vi.mocked(toastWarning).mock.calls[0][0];
    expect(notice.msg).toContain('no lock file');
    expect(notice.action?.label).toBe('Update anyway');
    await notice.action?.onClick();
    expect(accept).toHaveBeenCalledWith('pending-review');
  });

  it('keeps built-in rows out of removal and distinguishes a marketplace listing from an install', () => {
    const builtIn: FixedExtensionEntry = {
      type: 'builtin',
      name: 'memory',
      description: '',
      enabled: true,
    };
    const { items } = makeItems([builtIn], []);
    expect(items[0].source).toBe('builtin');
    expect(items[0].menu).toEqual([{ label: 'Configure…', onSelect: expect.any(Function) }]);
    expect(items[1].source).toBe('market');
    expect(items[1].installed).toBe(false);
  });
});
