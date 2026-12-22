import { createRef } from 'react';
import { render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { toastWarning } from '../../toasts';
import bundledCredits from '../baam/credits.fallback.json';
import { readCreditsDocument, registryCredit } from '../baam/credits';
import { FALLBACK_REGISTRY, type BaamRegistry } from '../baam/registry';
import type { FixedExtensionEntry } from '../ConfigContext';
import { CARD_COPY } from '../library/copy';
import { CURATOR, fact, madeBy } from '../library/cardTestHelpers';
import { LibraryCard } from '../library/LibraryCard';
import { LibraryRow } from '../library/LibraryRow';
import type { LibraryItem } from '../library';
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

function makeItems(
  entries: FixedExtensionEntry[],
  inventory: ExtensionUpdateRow[],
  listings: BaamRegistry = registry,
  credits: Parameters<typeof extensionLibrary>[0]['credits'] = null,
  defaultProvider: Parameters<typeof extensionLibrary>[0]['defaultProvider'] = null
) {
  const onRemove = vi.fn();
  const run = vi.fn();
  const install = vi.fn();
  const result = extensionLibrary(
    {
      extensions: entries,
      defaultProvider,
      credits,
      dialogs: <></>,
      onConfigure: vi.fn(),
      onRemove,
      onToggle: vi.fn(),
    },
    { inventory, ready: true, status: '', busy: false, refresh: vi.fn(), run },
    listings,
    install,
    new Map()
  );
  return { ...result, onRemove, run, install };
}

const control = (item: LibraryItem) => ({ kind: 'extension' as const, item, run: vi.fn() });
const rowFor = (item: LibraryItem) => (
  <ul>
    <LibraryRow {...control(item)} query="" selected={false} open={vi.fn()} />
  </ul>
);
const cardFor = (item: LibraryItem) => (
  <LibraryCard {...control(item)} panel={createRef()} close={vi.fn()} onTag={vi.fn()} />
);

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
    // Configure is F, Remove the delete key (`shortcuts/menuKeys.ts`).
    expect(owned.menu).toMatchObject([
      { label: 'Configure…', action: 'configure' },
      { kind: 'separator' },
      { label: 'Remove…', action: 'delete' },
    ]);
    expect(onRemove).toHaveBeenCalledWith(extension);
    expect(extensionItemId({ ...extension, removalId: 'gptr' })).not.toEqual(owned.id);
  });

  it.each([
    ['StudyMarker', 'Private · unverified', 'unconfirmed'],
    ['CDWAgent', 'Private', 'on'],
    ['gptr', 'Public', 'on'],
  ])('shows the protection of %s on installed and catalog rows and cards', (name, label, state) => {
    vi.stubGlobal('localStorage', {
      getItem: (key: string) =>
        key === 'biorouter.baam.privateExtensionKeys' ? '["studymarker"]' : null,
    });
    const key = name.toLowerCase();
    const local = {
      ...extension,
      name,
      removalId: key,
      args: ['run', '--directory', '/config/extensions/' + key, key],
    };
    const { items } = makeItems(
      [local],
      [{ ...row, name, registryId: key, folderName: key, entryPoint: key }],
      { ...registry, extensions: [{ ...listing, id: key, extension_name: key, name: 'Example' }] },
      null,
      { name: 'Example provider', tier: 'public' }
    );
    expect(items.map((item) => item.source)).toEqual(['installed', 'market']);
    for (const item of items) {
      for (const view of [rowFor, cardFor]) {
        const { unmount } = render(view(item));
        if (label === 'Public' && view === rowFor) {
          expect(screen.queryByTestId('privacy-badge')).toBeNull();
        } else {
          const badge = screen.getByTestId('privacy-badge');
          expect(badge.textContent).toBe(label);
          expect(badge).toHaveAttribute('data-enforcement', state);
        }
        if (state === 'unconfirmed') {
          expect(document.body).toHaveTextContent(
            /confirm that access is limited to private models/
          );
          expect(document.body).not.toHaveTextContent(/unavailable in new chats/i);
        }
        unmount();
      }
    }
  });

  it('marks a private row alone, and says on its chip where the tier comes from and whose it is', () => {
    const theirs = FALLBACK_REGISTRY.extensions.find((item) => item.id === 'cdw')!;
    const { items } = makeItems([extension], [row], {
      ...registry,
      extensions: [listing, theirs],
    });
    const [owned, open, closed] = items;
    // An institution is not a thing to act on, so it costs no line of the row.
    expect(items.map((item) => item.notice)).toEqual([undefined, undefined, undefined]);
    for (const item of [owned, open]) {
      const { unmount } = render(rowFor(item));
      expect(screen.queryByTestId('privacy-badge')).toBeNull();
      expect(document.body).not.toHaveTextContent(/Public|Affiliation|1\.4\.0|1\.5\.0/);
      unmount();
    }
    render(rowFor(closed));
    const chip = screen.getByTestId('privacy-badge');
    const help = 'Private: published on the Biorouter marketplace. Affiliation: UCSF.';
    expect(chip).toHaveAccessibleDescription(help);
    // One mark: the chip itself takes the keyboard, with no glyph beside it.
    expect([...document.querySelectorAll('.br-library-badges :is(button, [tabindex])')]).toEqual([
      chip,
    ]);
    // A screen reader on the row hears its tier, with its description.
    expect(screen.getByRole('button', { name: theirs.name })).toHaveAccessibleDescription(
      new RegExp('^' + theirs.description.slice(0, 40) + '.* Private\\s*' + help + '$')
    );
  });

  it('gives every listing its tier, whose it is, its credit, version and source in its card', () => {
    const credits = readCreditsDocument(bundledCredits)!;
    const { items } = makeItems([], [], FALLBACK_REGISTRY, credits);
    expect(items).toHaveLength(FALLBACK_REGISTRY.extensions.length);
    for (const [i, entry] of FALLBACK_REGISTRY.extensions.entries()) {
      const credit = registryCredit(credits, 'extensions', entry.id)!;
      const { unmount } = render(rowFor(items[i]));
      expect(document.body, entry.id).not.toHaveTextContent(credit.line);
      expect(document.body, entry.id).not.toHaveTextContent(/Curated|Made by/);
      expect(screen.queryAllByTestId('privacy-badge'), entry.id).toHaveLength(
        items[i].tier === 'private' ? 1 : 0
      );
      unmount();

      const opened = render(cardFor(items[i]));
      const card = screen.getByRole('dialog', { name: entry.name });
      expect(fact(card, CARD_COPY.madeBy), entry.id).toBe(madeBy(credit.line));
      expect(fact(card, CARD_COPY.curatedBy), entry.id).toBe(CURATOR);
      expect(fact(card, CARD_COPY.version)).toBe(
        CARD_COPY.version + ' ' + entry.version.replace('v', '')
      );
      expect(fact(card, CARD_COPY.license)).toBe(CARD_COPY.license + ' ' + entry.license);
      expect(fact(card, 'Publisher')).toBe('Publisher ' + entry.organization);
      expect(fact(card, CARD_COPY.source)).toBe(
        CARD_COPY.source + ' ' + entry.github.split('/').slice(3, 5).join('/')
      );
      expect(fact(card, CARD_COPY.tags)).toBe(CARD_COPY.tags + ' ' + entry.tags.join(', '));
      const tier = card.querySelector('.br-library-tier');
      const isPrivate = items[i].tier === 'private';
      expect(tier, entry.id).toHaveTextContent(
        (isPrivate ? 'Private' : 'Public') +
          'Published on the Biorouter marketplace.' +
          (entry.affiliation?.length ? ' Affiliation: UCSF.' : '')
      );
      opened.unmount();
    }
    expect(items.filter((item) => item.affiliation).length).toBeGreaterThan(0);
  });

  it('gives an installed copy its own version, and how it updates, in its card', () => {
    const credits = readCreditsDocument(bundledCredits)!;
    const credit = registryCredit(credits, 'extensions', listing.id)!;
    vi.stubGlobal('electron', { applyExtensionUpdates: vi.fn() });
    const version = (inventory: ExtensionUpdateRow) => {
      const [owned] = makeItems([extension], [inventory], registry, credits).items;
      const { unmount } = render(cardFor(owned));
      const card = screen.getByRole('dialog', { name: listing.name });
      expect(fact(card, CARD_COPY.madeBy)).toBe(madeBy(credit.line));
      expect(fact(card, CARD_COPY.license)).toBe(CARD_COPY.license + ' ' + listing.license);
      expect(fact(card, 'Name')).toBe('Name gptr');
      expect(fact(card, 'Type')).toBe('Type stdio');
      const text = fact(card, CARD_COPY.version);
      unmount();
      return text;
    };
    expect(version(row)).toBe('Version 1.4.01.5.0 is available.');
    expect(version({ ...row, updateVersion: undefined })).toBe(
      'Version 1.4.0Updates in the background.'
    );
    vi.stubGlobal('electron', {});
    expect(version({ ...row, updateVersion: undefined })).toBe('Version 1.4.0');
  });

  it('lists the tools a configured extension is held to', () => {
    const [held] = makeItems([{ ...extension, available_tools: ['r', 'inspect'] }], []).items;
    render(cardFor(held));
    const list = screen.getByRole('heading', { name: 'Available tools' }).nextElementSibling!;
    expect([...list.children].map((entry) => entry.textContent)).toEqual(['r', 'inspect']);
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
    expect(items[0].menu).toEqual([
      { label: 'Configure…', action: 'configure', onSelect: expect.any(Function) },
    ]);
    expect(items[1].source).toBe('market');
    expect(items[1].installed).toBe(false);
  });
});
