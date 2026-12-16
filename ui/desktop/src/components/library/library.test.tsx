import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { runInNewContext } from 'node:vm';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { createElement } from 'react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { client } from '../../api/client.gen';
import { menuKeys } from '../../test/menuKeys';
import { resetPackageIconsForTests } from '../../utils/packageIcons';
import bundledCredits from '../baam/credits.fallback.json';
import { readCreditsDocument, registryCredit } from '../baam/credits';
import { FALLBACK_REGISTRY } from '../baam/registry';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { getExtensionDetails, presentableLoad, skillTopic, startHere } from './catalog';
import { CategoryIcon, Tile } from './Artwork';
import { CURATOR, fact, madeBy } from './cardTestHelpers';
import { CARD_COPY } from './copy';
import { categories, glyphs } from './glyphs';
import { leadOf } from './lead';
import { LibraryCard } from './LibraryCard';
import { LibraryPage } from './LibraryPage';
import { highlightedParts, publicKey, rank, searchLibrary, trustedUrl } from './search';
import skillTopics from './skillTopics.json';
import type { LibraryItem, LibraryKind, LibraryPageProps } from './types';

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
  it('files every bundled skill under exactly one topic, and nothing else', () => {
    // A skill new to the bundled catalog needs a line in skillTopics.json.
    const filed = Object.values(skillTopics.topics).flat();
    expect([...filed].sort()).toEqual(FALLBACK_REGISTRY.skills.map((skill) => skill.id).sort());
  });
  it('draws every topic, and files a skill it does not know by its BAAM category', () => {
    const topics = Object.keys(skillTopics.topics);
    expect(Object.keys(categories.skill)).toEqual(topics);
    for (const topic of topics) expect(glyphs.has(categories.skill[topic]), topic).toBe(true);
    const known = new Set(FALLBACK_REGISTRY.skills.map((skill) => skill.category));
    expect(Object.keys(skillTopics.fallback).sort()).toEqual([...known].sort());
    for (const category of known) expect(topics).toContain(skillTopic('new-skill', category));
    expect(skillTopic('single-cell', 'Core')).toBe('Omics & single-cell');
    expect(skillTopic('new-skill', 'Something new')).toBe('Something new');
  });
  it('opens on published listings only, with enough left once several are installed', () => {
    for (const [kind, published] of [
      ['skill', FALLBACK_REGISTRY.skills],
      ['extension', FALLBACK_REGISTRY.extensions],
    ] as const) {
      const ids = startHere[kind] ?? [];
      expect(new Set(ids).size).toBe(ids.length);
      expect(ids.length).toBeGreaterThanOrEqual(8);
      for (const id of ids)
        expect(
          published.some((entry) => entry.id === id),
          id
        ).toBe(true);
    }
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

describe("an item's own icon", () => {
  const colour = (n: number) => '#00000' + n;
  const icon = (n: number) => ({ color: colour(n), marks: [{ d: 'M2 2L14 14', stroke: 0 }] });
  const tiles: Array<[LibraryKind, Partial<LibraryItem>]> = [
    ['skill', { source: 'market', registryId: 'single-cell', id: 'market:single-cell' }],
    ['skill', { source: 'installed', id: '["/skills/x"]', name: 'plate-reader' }],
    [
      'skill',
      { source: 'installed', id: '["/skills/y"]', name: 'Media Pack', fold: 'bundle:media/' },
    ],
    ['skill', { source: 'builtin', id: 'context:knowledge-bases', name: 'Knowledge' }],
    ['skill', { source: 'builtin', id: 'context:office-word', name: 'Word documents' }],
    ['extension', { source: 'market', registryId: 'gptr', id: 'market:gptr' }],
    ['extension', { source: 'installed', rowAttributes: { 'data-extension-name': 'SPOKEAgent' } }],
    ['extension', { source: 'builtin', rowAttributes: { 'data-extension-name': 'developer' } }],
    ['workflow', { source: 'personal', id: 'qc.yaml', enabled: false }],
  ];
  const draw = () =>
    tiles.map(([kind, own], i) => {
      const of = { id: 'x', source: 'personal', name: 'x', description: '', ...own } as LibraryItem;
      return render(<Tile kind={kind} item={of} large={i === 0} />).container;
    });
  const drawnIn = (container: HTMLElement) =>
    (container.firstElementChild as HTMLElement).style.getPropertyValue('--pi');

  beforeEach(() => {
    client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        Response.json({
          revision: '1',
          market: { 'skill:single-cell': icon(1), 'extension:gptr': icon(6) },
          skills: { 'plate-reader': icon(2), media: icon(0), 'office-word': icon(5) },
          bundles: { media: icon(3), 'knowledge-bases': icon(4) },
          extensions: { spoke: icon(7), developer: icon(8) },
          workflows: { 'qc.yaml': icon(9) },
        })
      )
    );
  });
  afterEach(() => {
    resetPackageIconsForTests();
    client.setConfig({ headers: { 'X-Secret-Key': null } });
    vi.unstubAllGlobals();
  });

  it('is found under the id each page lists the item by, on or off', async () => {
    const drawn = draw();
    await waitFor(() => expect(drawnIn(drawn[0])).not.toBe(''));
    expect(drawn.map(drawnIn)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9].map(colour));
    expect(drawn.map(({ firstElementChild: tile }) => tile?.getAttribute('data-size'))).toEqual([
      '56',
      ...Array(8).fill('36'),
    ]);
  });

  it('asks again as a page opens, and once for all of its rows', async () => {
    draw();
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    cleanup();
    await new Promise((resolve) => setTimeout(resolve, 5));
    draw();
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  /**
   * The app holds no picture for any item: not by its name, its words or its topic. Until the
   * daemon answers, the tile's place is there and empty; an answer that fails draws the plain mark
   * of its kind.
   */
  it('never draws a picture of its own choosing, before an answer or after a failed one', async () => {
    const named = {
      id: 'local',
      source: 'installed',
      name: 'gptr',
      description: 'Clinical genomics in R, with plots and SQL',
      tags: ['genomics', 'clinical'],
      keywords: ['database'],
      category: 'Clinical & health',
    } as LibraryItem;
    const answers = [
      () => new Promise<Response>(() => {}),
      async () => new Response('', { status: 404 }),
      async () => Response.json({ revision: '1', skills: {} }),
    ];
    vi.mocked(fetch).mockImplementation(() => answers.shift()!());
    const tile = () => render(<Tile kind="skill" item={named} />).container.firstElementChild!;

    const waiting = tile();
    expect(waiting).toBeEmptyDOMElement();
    expect(waiting).toHaveStyle({ width: '36px', height: '36px', visibility: 'hidden' });
    cleanup();
    resetPackageIconsForTests();

    const failed = tile();
    const plain = render(<ENTITY_ICONS.skill />).container.innerHTML;
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(failed.innerHTML).toBe(plain));
    expect(failed).not.toHaveAttribute('data-own');

    window.dispatchEvent(new Event('focus'));
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3));
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(failed.innerHTML).toBe(plain);
    expect(failed).not.toHaveAttribute('data-own');
  });
});

describe('a section heading', () => {
  it('draws its category, and the plain mark of its kind for one it has no drawing for', () => {
    const heading = (kind: LibraryKind, category: string) =>
      render(<CategoryIcon kind={kind} category={category} />).container.firstElementChild!;
    const known = heading('skill', 'Sequencing & genomics');
    expect(known.querySelectorAll('path')).toHaveLength(2);
    for (const kind of ['skill', 'extension', 'workflow'] as const)
      for (const category of ['Other', 'Something new', 'constructor']) {
        const plain = render(createElement(ENTITY_ICONS[kind])).container.innerHTML;
        expect(heading(kind, category).innerHTML, `${kind} ${category}`).toBe(plain);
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
    expect(searchLibrary([item, copy], 'alp', new Set())).toMatchObject({
      yours: [copy],
      market: [],
    });
    expect(searchLibrary([item, copy], 'alp', new Set(['alpha']))).toMatchObject({
      yours: [],
      market: [item],
    });
    expect(publicKey('skill', { ...copy, registryId: undefined })).toBeNull();
  });
});

describe('a bundle in the library', () => {
  beforeEach(() => sessionStorage.removeItem('biorouter:library-folds'));

  const member = (name: string, more: Partial<LibraryItem> = {}): LibraryItem => ({
    id: 'member:' + name,
    source: 'installed',
    name,
    description: 'Writes ' + name,
    enabled: true,
    onToggle: vi.fn(),
    ...more,
  });
  const pack = (more: Partial<LibraryItem> = {}): LibraryItem => ({
    id: 'bundle:writing',
    source: 'installed',
    name: 'writing',
    description: 'One voice for all of it.',
    prefix: '2 of 3 on',
    enabled: true,
    switchState: 'some',
    fold: 'bundle:writing',
    onToggle: vi.fn(),
    members: [member('writing'), member('emails', { enabled: false }), member('slides')],
    ...more,
  });
  const other = member('zotero', { id: 'single:zotero' });
  const page = (items: LibraryItem[]) =>
    render(<LibraryPage kind="skill" items={items} addActions={[]} onCreate={vi.fn()} />);
  const ids = () =>
    [...document.querySelectorAll('[data-library-id]')].map((row) =>
      row.getAttribute('data-library-id')
    );
  const search = (value: string) =>
    fireEvent.change(screen.getByRole('searchbox'), { target: { value } });
  const chevron = () => screen.getByRole('button', { name: 'Show the 3 skills in writing' });

  it('is one row and one in the count, and opens its members in place', () => {
    page([pack(), other]);
    expect(screen.getByRole('button', { name: /^Local/ })).toHaveTextContent(/2$/);
    expect(ids()).toEqual(['bundle:writing', 'single:zotero']);
    expect(chevron()).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(chevron());
    expect(chevron()).toHaveAttribute('aria-expanded', 'true');
    const list = document.getElementById(chevron().getAttribute('aria-controls')!)!;
    expect(list).toHaveAccessibleName('writing');
    expect(
      within(list)
        .getAllByRole('listitem')
        .map((row) => row.getAttribute('data-library-id'))
    ).toEqual(['member:writing', 'member:emails', 'member:slides']);
    expect(screen.queryByRole('dialog')).toBeNull();

    fireEvent.click(chevron());
    expect(ids()).toEqual(['bundle:writing', 'single:zotero']);
  });

  it('has the letters of its own menu, and its members have theirs', async () => {
    const bundle = pack();
    page([bundle]);
    const keyOf = (label: string) => new Map(menuKeys(screen.getByRole('menu'))).get(label);
    const open = async (name: string) => {
      fireEvent.contextMenu(screen.getByRole('button', { name }));
      return screen.findByRole('menu');
    };
    const menu = await open('writing');
    expect(keyOf('Turn on')).toBe('T');
    expect(keyOf('Show details')).toBe('V');
    fireEvent.keyDown(menu, { key: 't', code: 'KeyT' });
    await waitFor(() => expect(bundle.onToggle).toHaveBeenCalledWith(true));
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());

    fireEvent.click(chevron());
    const emails = bundle.members![1];
    fireEvent.keyDown(await open('emails'), { key: 't', code: 'KeyT' });
    await waitFor(() => expect(emails.onToggle).toHaveBeenCalledWith(true));
    expect(bundle.onToggle).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());

    fireEvent.keyDown(await open('slides'), { key: 'v', code: 'KeyV' });
    expect(await screen.findByRole('dialog', { name: 'slides' })).toBeInTheDocument();
  });

  it('has a switch that says some, and turns the rest on from there', () => {
    const bundle = pack();
    const { rerender } = page([bundle]);
    const toggle = screen.getByRole('checkbox', { name: 'writing' });
    expect(toggle).toHaveAttribute('aria-checked', 'mixed');
    expect(toggle).toHaveAccessibleDescription('2 of 3 on · One voice for all of it.');
    fireEvent.click(toggle);
    expect(bundle.onToggle).toHaveBeenCalledWith(true);

    const on = pack({ switchState: 'on' });
    rerender(<LibraryPage kind="skill" items={[on]} addActions={[]} onCreate={vi.fn()} />);
    expect(screen.getByRole('checkbox', { name: 'writing' })).toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: 'writing' }));
    expect(on.onToggle).toHaveBeenCalledWith(false);
  });

  it('opens on the members a search finds, and is as it was once the search is cleared', () => {
    page([pack(), other]);
    search('emails');
    expect(ids()).toEqual(['bundle:writing', 'member:emails']);
    search('writing');
    expect(ids()).toEqual(['bundle:writing']);
    search('');
    expect(ids()).toEqual(['bundle:writing', 'single:zotero']);

    // Open before the search, closed in it, open again after it.
    fireEvent.click(chevron());
    search('slides');
    expect(ids()).toEqual(['bundle:writing', 'member:slides']);
    fireEvent.click(chevron());
    expect(ids()).toEqual(['bundle:writing']);
    search('');
    expect(ids()).toHaveLength(5);
  });

  it('opens a card for the bundle and, from it, one for each member', async () => {
    page([pack(), other]);
    fireEvent.click(screen.getByRole('button', { name: 'writing' }));
    const card = await screen.findByRole('dialog', { name: 'writing' });
    expect(within(card).getByRole('checkbox')).toHaveAttribute('aria-checked', 'mixed');
    expect(card).toHaveTextContent('2 of 3 on');
    fireEvent.click(within(card).getByRole('button', { name: 'emails' }));
    const next = await screen.findByRole('dialog', { name: 'emails' });
    expect(within(next).getByRole('switch')).not.toBeChecked();
    expect(screen.queryByRole('dialog', { name: 'writing' })).toBeNull();
  });
});

function Location() {
  return <output data-testid="route">{useLocation().search}</output>;
}

describe('library controls', () => {
  beforeEach(() => {
    // A fold the person works holds for the rest of that window's session.
    sessionStorage.removeItem('biorouter:library-folds');
  });

  it('restores the public card without installing and preserves unrelated route state on close', async () => {
    const install = vi.fn();
    render(
      <MemoryRouter initialEntries={['/skills?section=skillsCapability&item=skill:alpha']}>
        <Location />
        <LibraryPage
          kind="skill"
          items={[{ ...item, primary: { label: 'Install', action: null, onSelect: install } }]}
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

describe('library folds', () => {
  beforeEach(() => sessionStorage.removeItem('biorouter:library-folds'));

  const bundled = (installed: string[] = []): LibraryItem[] =>
    FALLBACK_REGISTRY.skills.map((skill) => ({
      id: 'market:' + skill.id,
      registryId: skill.id,
      source: 'market',
      name: skill.name,
      description: skill.description,
      category: skill.category,
      installed: installed.includes(skill.id),
    }));
  const mine = (count: number, more: Partial<LibraryItem> = {}): LibraryItem[] =>
    Array.from({ length: count }, (_, i) => ({
      id: '/skills/mine-' + i,
      source: 'installed',
      name: 'Mine ' + String(i).padStart(2, '0'),
      description: 'An installed skill',
      enabled: true,
      ...more,
    }));
  const page = (
    items: LibraryItem[],
    kind: LibraryKind = 'skill',
    props?: Partial<LibraryPageProps>
  ) => <LibraryPage kind={kind} items={items} addActions={[]} onCreate={vi.fn()} {...props} />;
  const section = (name: string) =>
    screen.getByRole('heading', { name: new RegExp('^' + name) }).closest('section')!;
  const names = (root: HTMLElement) =>
    within(root)
      .queryAllByRole('listitem')
      .map((row) => row.querySelector('[data-library-open]')!.getAttribute('aria-label'));
  const local = () => screen.getByRole('button', { name: /^Local/ });

  it('opens on everything installed, and holds a person\u2019s choice to close it', () => {
    const items = [
      ...mine(2),
      ...mine(1, { id: 'built-in', source: 'builtin', name: 'Ships with it' }),
    ];
    const first = render(page(items));
    expect(local()).toHaveAttribute('aria-expanded', 'true');
    expect(names(section('From the marketplace'))).toEqual(['Mine 00', 'Mine 01']);
    expect(names(section('Built into Biorouter'))).toEqual(['Ships with it']);
    fireEvent.click(local());
    expect(local()).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryAllByRole('listitem')).toHaveLength(0);
    first.unmount();
    render(page(items));
    expect(local()).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(local());
    expect(screen.getAllByRole('listitem')).toHaveLength(3);
  });

  it('folds a long installed group at ten rows, and never to hide one or two', () => {
    const first = render(page(mine(12)));
    expect(screen.getAllByRole('listitem')).toHaveLength(12);
    expect(screen.queryByRole('button', { name: /^Show/ })).toBeNull();
    first.unmount();
    render(page(mine(13)));
    expect(screen.getAllByRole('listitem')).toHaveLength(10);
    fireEvent.click(screen.getByRole('button', { name: 'Show all 13' }));
    expect(screen.getAllByRole('listitem')).toHaveLength(13);
  });

  it('puts an update first, then on, then off, and keeps every row in place once shown', () => {
    const items = [
      { ...mine(1)[0], id: 'c', name: 'Cedar', enabled: false },
      { ...mine(1)[0], id: 'b', name: 'Birch' },
      { ...mine(1)[0], id: 'a', name: 'Ash' },
      { ...mine(1)[0], id: 'z', name: 'Zelkova', enabled: false, updateVersion: '2.0' },
    ];
    const view = render(page(items));
    const shown = () => names(screen.getByRole('list'));
    expect(shown()).toEqual(['Zelkova', 'Ash', 'Birch', 'Cedar']);
    // Switched off, and updated: neither row leaves the spot the person is looking at.
    view.rerender(
      page(
        items.map((entry) =>
          entry.id === 'a'
            ? { ...entry, enabled: false }
            : entry.id === 'z'
              ? { ...entry, updateVersion: undefined }
              : entry
        )
      )
    );
    expect(shown()).toEqual(['Zelkova', 'Ash', 'Birch', 'Cedar']);
    view.unmount();
    render(page(items.map((entry) => (entry.id === 'a' ? { ...entry, enabled: false } : entry))));
    expect(shown()).toEqual(['Zelkova', 'Birch', 'Ash', 'Cedar']);
  });

  it('says so only when there is nothing at all, and leaves an empty Personal out', () => {
    const create = vi.fn();
    const first = render(page([], 'skill', { onCreate: create }));
    expect(screen.getByText(/^Nothing here yet\./)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Write a skill\u2026' }));
    expect(create).toHaveBeenCalledTimes(1);
    first.unmount();
    // Under an installed row the same words would be untrue; the Add menu holds the action.
    const second = render(page(mine(1), 'skill', { onCreate: create }));
    expect(screen.queryByRole('heading', { name: /^Personal/ })).toBeNull();
    expect(screen.queryByText(/ yet\b/)).toBeNull();
    expect(screen.queryByRole('button', { name: 'Write a skill\u2026' })).toBeNull();
    second.unmount();
    render(page(mine(1, { source: 'personal' })));
    expect(screen.getByRole('heading', { name: /^Personal/ })).toBeInTheDocument();
    expect(screen.queryByText(/ yet\b/)).toBeNull();
  });

  it('says a state once, first in the line, and names the row from the whole of it', () => {
    render(
      page(
        mine(1, {
          enabled: false,
          prefix: 'SPOKE',
          description: 'A long description, '.repeat(20).trim(),
          tier: 'private',
          tierHelp: 'Where it comes from.',
        }),
        'extension'
      )
    );
    const row = screen.getByRole('listitem');
    const opener = screen.getByRole('button', { name: 'Mine 00' });
    // Never cut in the document: the line ends where the row does, by CSS alone.
    const line = 'Off · SPOKE · ' + 'A long description, '.repeat(20).trim();
    // Then its tier, from the chip beside it, so a screen reader on the row hears both.
    expect(opener).toHaveAccessibleDescription(
      new RegExp('^' + line + ' Private\\s*Where it comes from\\.$')
    );
    expect(within(opener).getByText(line)).toBeInTheDocument();
    expect(within(row).getAllByText(/Private/)).toHaveLength(1);
    expect(opener).not.toHaveTextContent('Private');
  });

  it('opens a long marketplace on a few picks and one line per topic', () => {
    render(page(bundled(['anti-ai-writing'])));
    // The first pick is installed, so the next candidate takes its place.
    const candidates = (startHere.skill ?? []).filter((id) => id !== 'anti-ai-writing');
    const named = (id: string) => FALLBACK_REGISTRY.skills.find((skill) => skill.id === id)?.name;
    expect(names(section('Start here'))).toEqual(candidates.slice(0, 6).map(named));
    expect(screen.getAllByRole('listitem')).toHaveLength(6);

    const topics = Object.entries(skillTopics.topics);
    for (const [name, ids] of topics) {
      const row = screen.getByRole('button', { name: name + ', ' + ids.length + ' skills' });
      expect(row).toHaveAttribute('aria-expanded', 'false');
      expect(row).toHaveAccessibleDescription(ids.slice(0, 3).map(named).join(', '));
    }
    const [name, ids] = topics[0];
    const row = screen.getByRole('button', { name: new RegExp('^' + name) });
    fireEvent.click(row);
    expect(row).toHaveAttribute('aria-expanded', 'true');
    const opened = document.getElementById(row.getAttribute('aria-controls')!)!;
    // Every row of it, with no second fold inside.
    expect(names(opened)).toEqual(ids.map(named));
    expect(within(opened).queryByRole('button', { name: /^Show/ })).toBeNull();
    fireEvent.click(row);
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
  });

  it('keeps a pick where it is when it is installed from the page', () => {
    const view = render(page(bundled()));
    const before = names(section('Start here'));
    view.rerender(page(bundled([startHere.skill![0]])));
    expect(names(section('Start here'))).toEqual(before);
  });

  const extensions = (count: number, installed: string[] = []): LibraryItem[] =>
    Array.from({ length: count }, (_, i) => {
      const listing = FALLBACK_REGISTRY.extensions[i];
      const id = listing?.id ?? 'later-' + i;
      return {
        id: 'market:' + id,
        registryId: id,
        source: 'market',
        name: listing?.name ?? 'Later ' + i,
        description: 'An extension',
        category: i % 2 ? 'Clinical' : 'Literature',
        installed: installed.includes(id),
      };
    });

  it('opens the extensions on six picks, and holds the rest behind one line', () => {
    const count = FALLBACK_REGISTRY.extensions.length;
    const [first, ...others] = startHere.extension!;
    const view = render(page(extensions(count, [first]), 'extension'));
    const named = (id: string) =>
      FALLBACK_REGISTRY.extensions.find((extension) => extension.id === id)?.name;
    expect(names(section('Start here'))).toEqual(others.slice(0, 6).map(named));
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
    expect(screen.queryByRole('heading', { name: /^Clinical/ })).toBeNull();

    const all = screen.getByRole('button', { name: 'Show all ' + count + ' extensions' });
    expect(all).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(all);
    // In place: the picks stay, and every group follows with its own fold.
    expect(names(section('Start here'))).toEqual(others.slice(0, 6).map(named));
    const groups = document.getElementById(
      screen.getByRole('button', { name: 'Show fewer' }).getAttribute('aria-controls')!
    )!;
    expect(within(groups).getAllByRole('heading')).toHaveLength(2);
    expect(within(groups).getAllByRole('button', { name: 'Show all ' + count / 2 })).toHaveLength(
      2
    );
    view.unmount();
    // It holds for the session, as every fold does.
    render(page(extensions(count, [first]), 'extension'));
    fireEvent.click(screen.getByRole('button', { name: 'Show fewer' }));
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
  });

  it('starts on nothing that has something to sort out first', () => {
    const [first, ...others] = startHere.extension!;
    const items = extensions(FALLBACK_REGISTRY.extensions.length).map((entry) =>
      entry.registryId === first ? { ...entry, notice: 'This name is taken.' } : entry
    );
    render(page(items, 'extension'));
    expect(names(section('Start here'))).toHaveLength(6);
    expect(names(section('Start here'))[0]).toBe(
      FALLBACK_REGISTRY.extensions.find((extension) => extension.id === others[0])?.name
    );
  });

  it('switches extensions to topics by themselves once there are more than 36', () => {
    const first = render(page(extensions(36), 'extension'));
    expect(screen.getByRole('button', { name: 'Show all 36 extensions' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Literature, / })).toBeNull();
    first.unmount();
    render(page(extensions(37), 'extension'));
    expect(screen.getByRole('heading', { name: 'Start here' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Show all/ })).toBeNull();
    expect(screen.getByRole('button', { name: 'Literature, 19 extensions' })).toHaveAttribute(
      'aria-expanded',
      'false'
    );
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
  });

  it('opens the one line for a linked extension, down to its row', async () => {
    const count = FALLBACK_REGISTRY.extensions.length;
    // The last of its group, so behind the group's own fold as well.
    const last = FALLBACK_REGISTRY.extensions[count - 1];
    render(
      <MemoryRouter initialEntries={['/extensions?item=extension:' + last.id]}>
        {page(extensions(count), 'extension')}
      </MemoryRouter>
    );
    expect(await screen.findByRole('dialog', { name: last.name })).toBeInTheDocument();
    const rows = document.querySelectorAll(`[data-library-id="market:${last.id}"]`);
    expect(rows[rows.length - 1].closest('[id="extension-marketplace"]')).not.toBeNull();
    expect(
      screen.getByRole('button', { name: 'Show all ' + count / 2, hidden: true })
    ).toBeInTheDocument();
  });

  it('opens the folds that hold a linked item and brings its row into view', async () => {
    // Let a frame an earlier page asked for pass first.
    await new Promise(requestAnimationFrame);
    const scroll = vi.spyOn(Element.prototype, 'scrollIntoView');
    try {
      render(
        <MemoryRouter initialEntries={['/skills?item=skill:geospatial-science']}>
          {page(bundled())}
        </MemoryRouter>
      );
      expect(await screen.findByRole('dialog', { name: 'Geospatial Science' })).toBeInTheDocument();
      expect(
        screen.getByRole('button', { name: /^Math & physical sciences/, hidden: true })
      ).toHaveAttribute('aria-expanded', 'true');
      await waitFor(() =>
        expect(scroll.mock.contexts.map((row) => (row as HTMLElement).dataset.libraryId)).toEqual([
          'market:geospatial-science',
        ])
      );
    } finally {
      scroll.mockRestore();
    }
  });

  it('opens Local and its group for an item a page asks it to show', () => {
    sessionStorage.setItem('biorouter:library-folds', JSON.stringify({ 'skill:installed': false }));
    render(page(mine(20), 'skill', { revealId: '/skills/mine-17' }));
    expect(local()).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getAllByRole('listitem')).toHaveLength(20);
  });

  it('leaves every fold as the person left it when a search ends', async () => {
    const stored = () => sessionStorage.getItem('biorouter:library-folds');
    render(page([...mine(3), ...bundled()]));
    fireEvent.click(local());
    const topic = screen.getByRole('button', { name: /^Math & physical sciences/ });
    expect(local()).toHaveAttribute('aria-expanded', 'false');
    const before = stored();
    const search = screen.getByRole('searchbox');
    // One from Local, one from a folded topic: the search shows both, and opening either card
    // is no reason to open its fold.
    for (const [query, name] of [
      ['mine 01', 'Mine 01'],
      ['geospatial', 'Geospatial Science'],
    ]) {
      fireEvent.change(search, { target: { value: query } });
      fireEvent.click(screen.getByRole('button', { name }));
      const dialog = await screen.findByRole('dialog', { name });
      fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }));
      fireEvent.change(search, { target: { value: '' } });
      expect(local()).toHaveAttribute('aria-expanded', 'false');
      expect(stored()).toBe(before);
    }
    expect(topic).not.toBeInTheDocument();
    expect(screen.queryAllByRole('button', { name: /, \d+ skills$/, expanded: true })).toEqual([]);
    expect(names(section('Start here'))).toHaveLength(6);
  });

  it('leaves the folds alone when a card asks for another row during a search', async () => {
    sessionStorage.setItem('biorouter:library-folds', JSON.stringify({ 'skill:installed': false }));
    const items = [...mine(3), ...bundled()];
    const view = render(page(items));
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'mine' } });
    view.rerender(page(items, 'skill', { openRequest: { id: '/skills/mine-2' } }));
    const dialog = await screen.findByRole('dialog', { name: 'Mine 02' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }));
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '' } });
    expect(local()).toHaveAttribute('aria-expanded', 'false');
  });

  it('returns a search to the row opened from it where the page shows it', async () => {
    await new Promise(requestAnimationFrame);
    const scroll = vi.spyOn(Element.prototype, 'scrollIntoView');
    try {
      render(page([...mine(3), ...bundled()]));
      const search = screen.getByRole('searchbox');
      fireEvent.change(search, { target: { value: 'mine 01' } });
      fireEvent.click(screen.getByRole('button', { name: 'Mine 01' }));
      const dialog = await screen.findByRole('dialog', { name: 'Mine 01' });
      fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }));
      fireEvent.change(search, { target: { value: '' } });
      await waitFor(() =>
        expect(scroll.mock.contexts.map((row) => (row as HTMLElement).dataset.libraryId)).toEqual([
          '/skills/mine-1',
        ])
      );
    } finally {
      scroll.mockRestore();
    }
  });
});

describe('a row and its card', () => {
  const line = 'Adapted from a package by Someone (MIT) and 2 more.';
  const curator = 'Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.';
  const tools = (count: number) => Array.from({ length: count }, (_, i) => 'tool-' + (i + 1));
  const full = (over: Partial<LibraryItem> = {}): LibraryItem => ({
    id: 'full',
    source: 'installed',
    name: 'Full',
    description: 'Reads a table and says what is in it.',
    enabled: true,
    onToggle: () => {},
    tier: 'public',
    tierHelp: 'Public: installed from a file, not on the marketplace. Any model can call it.',
    affiliation: 'UCSF',
    about: ['More on what it is.'],
    credit: { line, curator },
    sourceUrl: 'https://github.com/someone/package',
    release: ['9.8.7', 'Up to date with BAAM.'],
    license: 'MIT',
    tags: ['Tables', 'Reports'],
    facts: [['Folder', '/skills/full']],
    download: { filename: 'full.zip', url: 'https://github.com/someone/package/full.zip' },
    onProvenance: () => {},
    sections: [{ title: 'Members', items: tools(7) }],
    ...over,
  });
  function open(item: LibraryItem, kind: LibraryKind = 'skill') {
    render(
      <LibraryPage
        kind={kind}
        items={[item]}
        registry={{ registry: FALLBACK_REGISTRY, live: true }}
        addActions={[]}
        onCreate={() => {}}
      />
    );
    const row = document.querySelector<HTMLElement>('[data-library-id]')!;
    fireEvent.click(within(row).getByRole('button', { name: item.name }));
    return { row, card: screen.getByRole('dialog', { name: item.name }) };
  }

  it('keeps the row to what it is and whether it is on, and opens everything else at once', () => {
    const { row, card } = open(full());
    expect(row).toHaveTextContent(/^FullReads a table and says what is in it\.$/);
    expect(row.querySelectorAll('[data-testid="privacy-badge"], .br-info-tip')).toHaveLength(0);

    // Every part, in the one order every kind has, as the card opens.
    expect(card.textContent).toBe(
      [
        'FullReads a table and says what is in it.',
        'On',
        'PublicInstalled from a file, not on the marketplace. Any model can call it. Affiliation: UCSF.',
        'More on what it is.',
        'Made by Adapted from a package by Someone (MIT) and 2 more',
        'Curated by Wanjun Gu, Baranzini Lab, UCSF',
        'Source someone/package',
        'Version 9.8.7Up to date with BAAM.',
        'License MIT',
        'Tags Tables, Reports',
        'Folder /skills/full',
        'Download full.zip',
        'Show provenance',
        'Members' + tools(6).join('') + 'Show all 7',
        'Close',
      ].join('')
    );
    expect(within(card).queryByRole('button', { name: 'Details' })).toBeNull();
    // The card's tier has its sentence beside it, so its chip opens no help.
    expect(within(card).getByTestId('privacy-badge')).not.toHaveAttribute('tabindex');
  });

  it('credits every listing in BAAM, in the words of the catalog', () => {
    const credits = readCreditsDocument(bundledCredits)!;
    const panel = { current: null };
    const card = (item: LibraryItem) => (
      <LibraryCard
        kind="skill"
        item={item}
        run={() => {}}
        panel={panel}
        close={() => {}}
        onTag={() => {}}
      />
    );
    const view = render(card(full()));
    for (const type of ['skills', 'extensions'] as const) {
      expect(FALLBACK_REGISTRY[type].length).toBeGreaterThan(20);
      for (const { id } of FALLBACK_REGISTRY[type]) {
        const credit = registryCredit(credits, type, id);
        view.rerender(card(full({ credit })));
        const dialog = screen.getByRole('dialog');
        expect(fact(dialog, CARD_COPY.madeBy), id).toBe(madeBy(credit!.line));
        expect(fact(dialog, CARD_COPY.curatedBy), id).toBe(CURATOR);
      }
    }
  });

  it('names an in-house credit once, as a value beside its label', () => {
    const { card } = open(
      full({ credit: { line: 'Made by the Baranzini Lab (Wanjun Gu, UCSF).', curator: null } })
    );
    expect(fact(card, CARD_COPY.madeBy)).toBe('Made by The Baranzini Lab (Wanjun Gu, UCSF)');
    expect(fact(card, CARD_COPY.curatedBy)).toBeNull();
  });

  it('shows six of a longer list and the rest in place, and folds no list of six', () => {
    const { card } = open(
      full({
        sections: [
          { title: 'Seven', items: tools(7) },
          { title: 'Six', items: tools(6) },
        ],
      })
    );
    const [seven, six] = within(card).getAllByRole('list');
    expect([seven.children.length, six.children.length]).toEqual([6, 6]);
    expect(within(card).getAllByRole('button', { name: /^Show all/ })).toHaveLength(1);
    const all = within(card).getByRole('button', { name: 'Show all 7' });
    expect(all).toHaveAttribute('aria-controls', seven.id);
    fireEvent.click(all);
    expect(seven.children).toHaveLength(7);
    expect(within(card).getByRole('button', { name: 'Show fewer' })).toHaveAttribute(
      'aria-expanded',
      'true'
    );
  });

  it('closes before it opens the record or searches a tag', async () => {
    const onProvenance = vi.fn(() => expect(screen.queryByRole('dialog')).not.toBeNull());
    const { card } = open(full({ onProvenance }));
    fireEvent.click(within(card).getByRole('button', { name: 'Show provenance' }));
    expect(onProvenance).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    fireEvent.click(screen.getByRole('button', { name: 'Full' }));
    fireEvent.click(screen.getByRole('button', { name: 'Reports' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(screen.getByRole('searchbox')).toHaveValue('Reports');
  });

  it('says what a waiting item waits for on its row and in its card, beside what it is', () => {
    const waiting = 'You changed this copy, so it no longer updates.';
    const { row, card } = open(full({ waiting, prefix: 'Edited copy' }));
    expect(row).toHaveTextContent(/^FullEdited copy · You changed this copy, so it no longer/);
    expect(row).not.toHaveTextContent('Reads a table');
    expect(card).toHaveAccessibleDescription('Reads a table and says what is in it.');
    expect(within(card).getByText(waiting)).toBeInTheDocument();
  });

  it('says being offline on the page, and how old the catalog is in the info mark', () => {
    const help = () => screen.getByRole('button', { name: 'About the marketplace' });
    const shown = (load: NonNullable<LibraryPageProps['registry']>) => (
      <LibraryPage kind="skill" items={[]} registry={load} addActions={[]} onCreate={() => {}} />
    );
    const registry = FALLBACK_REGISTRY;
    const view = render(shown({ registry, live: false }));
    expect(screen.getByText('Offline')).toBeInTheDocument();
    expect(help()).toHaveAccessibleDescription(
      'From BAAM, the Biorouter AI Agent Marketplace. Showing the bundled catalog.'
    );
    const line = screen.getByRole('heading', { name: 'Marketplace' }).parentElement!;
    expect(line).toContainElement(screen.getByRole('button', { name: 'Open in browser' }));

    view.rerender(shown({ registry, live: true, fetchedAt: '2026-10-01T12:00:00Z' }));
    expect(screen.queryByText('Offline')).toBeNull();
    expect(help()).toHaveAccessibleDescription(
      /^From BAAM, the Biorouter AI Agent Marketplace\. Checked .*2026.*\.$/
    );
  });

  it('leaves the standing sentences to the info marks', () => {
    render(
      <LibraryPage
        kind="skill"
        items={[full({ source: 'personal', id: 'own' }), full()]}
        registry={{ registry: FALLBACK_REGISTRY, live: true }}
        addActions={[]}
        onCreate={() => {}}
      />
    );
    const said = [...document.querySelectorAll('.br-library-measure *')].filter(
      (node) => !node.children.length && !node.closest('.sr-only') && node.textContent
    );
    const words = said.map((node) => node.textContent).join(' | ');
    expect(words).not.toMatch(/every new chat|From BAAM|Checked|From the marketplace|by you/);
    expect(screen.getByRole('button', { name: 'About Local' })).toHaveAccessibleDescription(
      'From the marketplace.'
    );
  });
});

describe('the line a card opens on', () => {
  const words = (text: string) => text.toLowerCase().match(/[a-z0-9]+/g) ?? [];

  it('never loses a word of a listing, and says none of it twice', () => {
    for (const { id, description } of [
      ...FALLBACK_REGISTRY.skills,
      ...FALLBACK_REGISTRY.extensions,
    ]) {
      const [lead, rest] = leadOf(description);
      expect(words(lead + ' ' + rest), id).toEqual(words(description));
      expect(lead.length, id).toBeLessThanOrEqual(360);
    }
  });

  it('parts after a sentence, else at a colon, else between words', () => {
    const tail = ' Then a second sentence that carries on for a good while longer.'.repeat(4);
    expect(leadOf('Short, and whole. Even with two.')).toEqual([
      'Short, and whole. Even with two.',
      '',
    ]);
    expect(leadOf('Reads tables, e.g. Excel ones, for you.' + tail)).toEqual([
      'Reads tables, e.g. Excel ones, for you.',
      tail.trim(),
    ]);
    const list = 'one thing and another, '.repeat(12).trim();
    expect(leadOf('Everything a lab needs for tables: ' + list)).toEqual([
      'Everything a lab needs for tables',
      'One' + list.slice(3),
    ]);
    const [lead, rest] = leadOf('word '.repeat(100).trim());
    expect([lead.endsWith('word…'), rest.startsWith('…word')]).toEqual([true, true]);
  });
});
