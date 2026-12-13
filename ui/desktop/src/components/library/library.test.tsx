import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { runInNewContext } from 'node:vm';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FALLBACK_REGISTRY } from '../baam/registry';
import { getExtensionDetails, presentableLoad } from './catalog';
import { assignments, glyphs } from './glyphs';
import { LibraryPage } from './LibraryPage';
import { fitLine } from './LibraryRow';
import { highlightedParts, publicKey, rank, searchLibrary, trustedUrl } from './search';
import type { LibraryItem } from './types';

describe('catalog boundaries', () => {
  it('ties each bundled extension description to the published BAAM copy and version', () => {
    const source = readFileSync(
      resolve(__dirname, '../../../../../landing/baam-details.js'),
      'utf8'
    );
    const site = { BAAM_DETAILS: {} as Record<string, Record<string, unknown>> };
    runInNewContext(source, { window: site });
    for (const listing of FALLBACK_REGISTRY.extensions) {
      const { domain, what, needs, tools, asks, sources } = site.BAAM_DETAILS[listing.id];
      expect(getExtensionDetails(listing.id, listing.version)).toEqual({
        version: listing.version,
        domain,
        what,
        needs,
        tools,
        asks,
        sources,
      });
      expect(getExtensionDetails(listing.id, listing.version + '.next')).toBeUndefined();
    }
    expect(getExtensionDetails('__proto__')).toBeUndefined();
  });
  it('maps each published ID to a local glyph', () => {
    for (const id of [
      ...FALLBACK_REGISTRY.skills.map((s) => 'skill-' + s.id),
      ...FALLBACK_REGISTRY.extensions.map((e) => 'ext-' + e.id),
      'wf-ehr-diabetes-dashboard',
      'ext-builtin-a2ui',
      'ext-builtin-autovisualiser',
      'ext-builtin-autovisualizer',
    ])
      expect(glyphs.has(assignments.get(id) ?? ''), id).toBe(true);
  });
  it('rejects malformed required fields and keeps valid private entries', () => {
    const entry = FALLBACK_REGISTRY.extensions[0];
    const registry = {
      ...FALLBACK_REGISTRY,
      extensions: [
        { ...entry, name: null },
        { ...entry, tags: [false, 'known'] },
      ],
    } as unknown as typeof FALLBACK_REGISTRY;
    expect(presentableLoad({ registry, live: true }).registry.extensions).toEqual([
      { ...entry, tags: ['known'] },
    ]);
  });
  it('limits browser handoffs to the expected origins and file types', () => {
    expect(trustedUrl('https://github.com/owner/repo/releases/download/v1/file.brxt', true)).toBe(
      true
    );
    for (const address of [
      'file:///tmp/copy.zip',
      'https://github.com.evil.test/file.zip',
      'https://user@github.com/file.zip',
      'https://github.com/file.exe?name=file.zip',
      'javascript:alert(1)',
    ]) {
      expect(trustedUrl(address, true)).toBe(false);
    }
  });
});

const item: LibraryItem = {
  id: 'market:alpha',
  registryId: 'alpha',
  source: 'market',
  name: 'Alpha',
  description: 'Review reports',
  category: 'Core',
};
const copy: LibraryItem = { ...item, id: '/private/home/alpha', source: 'installed' };
describe('library search', () => {
  it('ranks each term by its strongest field and requires all terms', () => {
    const names = rank(
      [
        { ...item, name: 'Report models', tags: ['Alpha'] },
        { ...item, name: 'Report Alpha' },
        { ...item, name: 'Alpha reports' },
        { ...item, name: 'Analysis', description: 'reports', category: 'Alpha' },
        { ...item, name: 'Notalpha' },
        { ...item, name: 'Alpha', description: 'data' },
      ],
      'ALP reP'
    ).map((i) => i.name);
    expect(names).toEqual(['Alpha reports', 'Report Alpha', 'Report models', 'Analysis']);
  });
  it('handles slashes, a single letter, and literal regex punctuation', () => {
    const slash = { ...item, keywords: ['/plot', 'r[stats]'] };
    expect(rank([slash], '/pl r[')).toEqual([slash]);
    expect(rank([item], 'p')).toEqual([]);
    expect(highlightedParts('R-scripting', 'r sc')).toEqual(['', 'R', '-', 'sc', 'ripting']);
  });
  it('deduplicates confirmed installs and holds the current marketplace slot', () => {
    expect(searchLibrary([item, copy], 'alp', new Set())).toEqual({ yours: [copy], market: [] });
    expect(searchLibrary([item, copy], 'alp', new Set(['alpha']))).toEqual({
      yours: [],
      market: [item],
    });
    expect(publicKey('skill', { ...copy, registryId: undefined })).toBeNull();
  });
  it('fits complete words and prefers a nearby sentence boundary', () => {
    expect(fitLine('A short line with more text', 14, (s) => s.length)).toBe('A short line…');
    expect(fitLine('A finished sentence. A further sentence.', 22, (s) => s.length)).toBe(
      'A finished sentence.'
    );
  });
});

function Location() {
  return <output data-testid="route">{useLocation().search}</output>;
}

describe('library controls', () => {
  beforeEach(() => {
    // Restoring a public card expands its category for the rest of that window's session.
    sessionStorage.removeItem('biorouter:library-folds');
  });

  it('restores the public card without installing and preserves unrelated route state on close', async () => {
    const install = vi.fn();
    render(
      <MemoryRouter initialEntries={['/skills?section=skillsCapability&item=skill:alpha']}>
        <Location />
        <LibraryPage
          kind="skill"
          items={[{ ...item, primary: { label: 'Install', onSelect: install } }]}
          onCreate={vi.fn()}
          addActions={[]}
        />
      </MemoryRouter>
    );
    const dialog = await screen.findByRole('dialog', { name: 'Alpha' });
    expect(install).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }));
    await waitFor(() =>
      expect(screen.getByTestId('route').textContent).toBe('?section=skillsCapability')
    );
  });
  it('keeps six results visible until expanded and bypasses folds during search', () => {
    const items = Array.from({ length: 9 }, (_, i) => ({
      ...item,
      id: 'entry-' + i,
      registryId: 'item-' + i,
      name: 'Sample ' + i,
    }));
    const page = <LibraryPage kind="skill" items={items} addActions={[]} onCreate={vi.fn()} />;
    const first = render(page);
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
    fireEvent.click(screen.getByRole('button', { name: 'Show all 9' }));
    expect(screen.getAllByRole('listitem')).toHaveLength(9);
    first.unmount();
    render(page);
    expect(screen.getAllByRole('listitem')).toHaveLength(9);
    fireEvent.click(screen.getByRole('button', { name: 'Show fewer' }));
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'sample' } });
    expect(screen.getAllByRole('listitem')).toHaveLength(8);
    fireEvent.click(screen.getByRole('button', { name: 'Show 1 more' }));
    expect(screen.getAllByRole('listitem')).toHaveLength(9);
  });
});
