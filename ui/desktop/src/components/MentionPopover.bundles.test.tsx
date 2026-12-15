import { act, fireEvent, render, screen } from '@testing-library/react';
import { createRef, useState } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import MentionPopover, { type DisplayItemWithMatch } from './MentionPopover';
import { writingBundle } from './skills/bundleTestHelpers';
import { SKILLS_COPY } from './skills/copy';
import { findRefTags } from '../utils/resourceRefs';
import type { CatalogSkill, CatalogView } from '../api';

/**
 * A bundle of skills is one row of the `/` list. Choosing it opens the list onto its skills, and a
 * skill is inserted as any other is, so `/wanjun-email-style` works whether or not it is in one.
 */
const mocks = vi.hoisted(() => ({ catalog: vi.fn() }));

vi.mock('../api', () => ({
  getActive: vi.fn(async () => ({ data: null })),
  listBases: vi.fn(async () => ({ data: [] })),
  getSlashCommands: vi.fn(async () => ({
    data: { commands: [{ command: 'compact', help: 'Compact', command_type: 'Builtin' }] },
  })),
  getSessionExtensions: vi.fn(async () => ({ data: { extensions: [] } })),
  skillCatalogHandler: (...args: unknown[]) => mocks.catalog(...args),
}));
vi.mock('./ConfigContext', () => ({ useConfig: () => ({ extensionsList: [] }) }));

const NAME = 'wanjun-writing-skills';
const EMAIL = 'wanjun-email-style';
const { skills, bundles } = writingBundle();
const single: CatalogSkill = {
  ...skills[0],
  name: 'zotero',
  description: 'Reads a reference library',
  bundle: null,
  slash: '/zotero',
  choice: 'zotero',
};

function serve(view: Partial<CatalogView>) {
  mocks.catalog.mockResolvedValue({
    data: { generation: 1, roots: [], skills: [], bundles: [], ...view },
  });
}

const onSelect = vi.fn();
const onClose = vi.fn();
type Handle = {
  getDisplayFiles: () => DisplayItemWithMatch[];
  selectFile: (index: number) => void;
};
const list = createRef<Handle>();

/** The part of the composer that holds the highlight: arrows move it, and typing resets it. */
function Composer({ query }: { query: string }) {
  const [state, setState] = useState({ query, index: 0 });
  if (state.query !== query) setState({ query, index: 0 });
  return (
    <MentionPopover
      ref={list}
      isOpen
      isSlashCommand
      query={query}
      position={{ x: 0, y: 400 }}
      selectedIndex={state.index}
      onSelectedIndexChange={(index) => setState((prev) => ({ ...prev, index }))}
      onSelect={onSelect}
      onClose={onClose}
    />
  );
}

const rows = () => screen.getAllByRole('option').map((row) => row.textContent ?? '');
/** Each row's first line. */
const names = () =>
  screen.getAllByRole('option').map((row) => row.querySelector('.text-text-default')?.textContent);
const highlighted = () => screen.getAllByRole('option', { selected: true })[0];
const enter = () =>
  act(() =>
    list.current!.selectFile(
      screen.getAllByRole('option').findIndex((row) => row === highlighted())
    )
  );

async function open(query = '') {
  const view = render(<Composer query={query} />);
  await screen.findAllByRole('option');
  return (next: string) => view.rerender(<Composer query={next} />);
}

beforeEach(() => {
  vi.clearAllMocks();
  Object.assign(window, {
    electron: { platform: 'darwin', getUserActionKey: vi.fn(async () => null) },
  });
  serve({ skills: [...skills, single], bundles });
});

describe('a bundle in the / list', () => {
  it('is one row, and opens in place onto the skills in it', async () => {
    await open();
    const row = screen.getByRole('option', { name: new RegExp('^' + NAME) });
    expect(row).toHaveTextContent(NAME + SKILLS_COPY.bundleSummary(6));
    expect(screen.queryByText(EMAIL)).toBeNull();
    const closed = rows().length;

    fireEvent.click(row);
    expect(onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    // Its skills are the rows after it, in the daemon's order, and all are still options of one list.
    const at = screen.getAllByRole('option').indexOf(row);
    expect(rows()).toHaveLength(closed + 6);
    expect(names().slice(at + 1, at + 7)).toEqual(bundles[0].skills);
    expect(list.current!.getDisplayFiles()).toHaveLength(closed + 6);

    fireEvent.click(row);
    expect(rows()).toHaveLength(closed);
  });

  it('gives its main skill to a second Enter', async () => {
    await open(NAME);
    expect(highlighted()).toHaveTextContent(SKILLS_COPY.bundleSummary(6));
    enter();
    expect(onSelect).not.toHaveBeenCalled();
    expect(highlighted()).toHaveAttribute('data-member');
    expect(highlighted()).toHaveTextContent(new RegExp('^' + NAME));
    enter();
    expect(findRefTags(onSelect.mock.calls[0][0])).toEqual([
      expect.objectContaining({ kind: 'skill', value: NAME }),
    ]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('finds a skill in it by what it says, when no name holds what was typed', async () => {
    await open('posters');
    expect(names().slice(0, 2)).toEqual([NAME, 'wanjun-slide-style']);
    expect(names().filter((name) => name?.startsWith('wanjun-'))).toHaveLength(2);
  });

  it('goes straight to a skill in it that the typed name finds', async () => {
    const type = await open('wanjun-email');
    expect(rows()).toHaveLength(2);
    expect(highlighted()).toHaveTextContent(new RegExp('^' + EMAIL));
    enter();
    expect(findRefTags(onSelect.mock.calls[0][0])).toEqual([
      expect.objectContaining({ kind: 'skill', value: EMAIL }),
    ]);
    // Clearing the search closes what the search opened.
    type('');
    expect(screen.queryByText(EMAIL)).toBeNull();
  });

  it('shows a skill as it is typed, and still finds every one by skill:', async () => {
    const type = await open('zot');
    expect(names()).toEqual(['zotero']);
    type('skill:zotero');
    expect(names()).toEqual(['zotero']);
    type('skill:' + EMAIL);
    expect(rows()).toHaveLength(2);
    expect(highlighted()).toHaveTextContent(new RegExp('^' + EMAIL));
  });

  it('keeps the skill: name of one that has no command to type', async () => {
    serve({ skills: [{ ...single, name: 'my skill', slash: null }] });
    await open('my');
    expect(rows()[0]).toMatch(/^skill:my skill/);
  });
});
