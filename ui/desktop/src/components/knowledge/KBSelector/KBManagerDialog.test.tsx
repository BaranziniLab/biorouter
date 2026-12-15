import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { KBManagerDialog } from './KBManagerDialog';
import { knowledgeCopy } from '../copy';
import { menuKeys } from '../../../test/menuKeys';

/**
 * The list-and-search half of the old `KBSelectorPalette.test.tsx`, ported when
 * §4.2 split that file. The DR-12 primary-repair cases went the other way, onto
 * `KBSelectorMenu.test.tsx`.
 */

const mocks = vi.hoisted(() => ({
  setPrimaryKbId: vi.fn(),
  toggleKbHidden: vi.fn(),
  refresh: vi.fn().mockResolvedValue(undefined),
  onOpenChange: vi.fn(),
  create: vi.fn(),
}));

const state = vi.hoisted(() => ({
  primaryKbId: 'alpha' as string | null,
  bases: [
    { id: 'alpha', name: 'Alpha', color: '#cf6d47', tier: 'private' },
    { id: 'beta', name: 'Beta', color: '#b85a32', tier: 'public' },
  ],
}));

vi.mock('../KnowledgeContext', () => ({
  useKnowledge: () => ({
    bases: state.bases,
    loading: false,
    primaryKbId: state.primaryKbId,
    hiddenKbIds: ['beta'],
    refresh: mocks.refresh,
    setPrimaryKbId: mocks.setPrimaryKbId,
    toggleKbHidden: mocks.toggleKbHidden,
  }),
}));

vi.mock('../hooks/useKnowledgeBases', () => ({
  useKnowledgeBases: () => ({
    create: mocks.create,
    exportArchive: vi.fn(),
    importArchive: vi.fn(),
    remove: vi.fn(),
    rename: vi.fn(),
  }),
}));

beforeAll(() => {
  // The dialog pulls in Radix primitives that observe their trigger.
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
});

afterAll(() => vi.unstubAllGlobals());

beforeEach(() => {
  vi.clearAllMocks();
  state.primaryKbId = 'alpha';
  state.bases = [
    { id: 'alpha', name: 'Alpha', color: '#cf6d47', tier: 'private' },
    { id: 'beta', name: 'Beta', color: '#b85a32', tier: 'public' },
  ];
  mocks.create.mockResolvedValue({ id: 'first-base' });
});

function open() {
  return render(<KBManagerDialog open onOpenChange={mocks.onOpenChange} />);
}

describe('KBManagerDialog', () => {
  it('lets a zero-base install create its first OKF base through one usable dialog', async () => {
    state.primaryKbId = null;
    state.bases = [];
    render(<KBManagerDialog open startInCreate onOpenChange={mocks.onOpenChange} />);

    expect(screen.getByRole('dialog', { name: 'Create knowledge base' })).toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: 'Knowledge bases' })).toBeNull();

    await userEvent.type(screen.getByTestId('knowledge-format-name'), 'First Base');
    await userEvent.click(screen.getByTestId('knowledge-format-submit'));

    expect(mocks.create).toHaveBeenCalledWith('first-base', 'First Base', { format: 'okf' });
    expect(mocks.setPrimaryKbId).toHaveBeenCalledWith('first-base');
    expect(mocks.refresh).toHaveBeenCalled();
  });

  /**
   * V3-R2-4. The manager is unmounted while the format chooser stands in for it, so what comes back
   * is a new dialog, and Radix put its first focus on the header's InfoTip (ringed after a
   * keyboard close) instead of the "Create knowledge base" button the person was on. The manager's
   * `onOpenAutoFocus` sends it back there, once, and only when it is returning from the chooser.
   */
  describe('focus when the format chooser closes', () => {
    it('returns to "Create knowledge base" on Escape', async () => {
      const user = userEvent.setup();
      open();
      await user.click(screen.getByTestId('knowledge-kb-create'));
      expect(screen.getByRole('dialog', { name: 'Create knowledge base' })).toBeInTheDocument();
      expect(screen.queryByTestId('knowledge-kb-create')).toBeNull();

      await user.keyboard('{Escape}');
      await waitFor(() => expect(screen.getByTestId('knowledge-kb-create')).toHaveFocus());
      // Not the InfoTip that sits first in the header.
      expect(
        screen.getByRole('button', { name: `About ${knowledgeCopy.manager.infoLabel}` })
      ).not.toHaveFocus();
    });

    it('returns to it on Cancel too', async () => {
      const user = userEvent.setup();
      open();
      await user.click(screen.getByTestId('knowledge-kb-create'));
      await user.click(screen.getByRole('button', { name: 'Cancel' }));
      await waitFor(() => expect(screen.getByTestId('knowledge-kb-create')).toHaveFocus());
    });

    it('returns to it when the chooser was the first thing opened (the picker row)', async () => {
      const user = userEvent.setup();
      render(<KBManagerDialog open startInCreate onOpenChange={mocks.onOpenChange} />);
      await user.keyboard('{Escape}');
      await waitFor(() => expect(screen.getByTestId('knowledge-kb-create')).toHaveFocus());
    });

    it('leaves a plain open on Radix first stop, and does not carry the return over to a reopen', async () => {
      const user = userEvent.setup();
      const { rerender } = open();
      expect(screen.getByTestId('knowledge-kb-create')).not.toHaveFocus();

      await user.click(screen.getByTestId('knowledge-kb-create'));
      await user.keyboard('{Escape}');
      await waitFor(() => expect(screen.getByTestId('knowledge-kb-create')).toHaveFocus());

      // Close the manager, open it again: a fresh open, not a return from the chooser.
      rerender(<KBManagerDialog open={false} onOpenChange={mocks.onOpenChange} />);
      expect(screen.queryByTestId('knowledge-kb-create')).toBeNull();
      rerender(<KBManagerDialog open onOpenChange={mocks.onOpenChange} />);
      expect(await screen.findByTestId('knowledge-kb-create')).not.toHaveFocus();
    });
  });

  // Two states per row, never three. Under the merged model membership and the
  // primary are the only two things a base can be, and the row body is the
  // "make primary" affordance.
  //
  // Spec 2.6: a switch is named by its row's visible label, the base's name, so
  // the name never depends on state and never reads "Toggle …" or "Include …".
  it('offers exactly one membership switch per row', () => {
    open();
    expect(screen.getByRole('switch', { name: 'Alpha' })).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Beta' })).toBeInTheDocument();
    expect(screen.getAllByRole('switch')).toHaveLength(2);
  });

  // Spec 3.12: one sentence under the title (it is the dialog's description),
  // the rest in an InfoTip, no footer Tip, and no mono id on any row: the id is
  // behind "Copy ID" in the row's menu.
  it('says one sentence, keeps ids off the rows, and copies an id from the menu', async () => {
    open();
    const dialog = screen.getByRole('dialog', { name: knowledgeCopy.manager.title });
    expect(dialog).toHaveAccessibleDescription(
      expect.stringContaining(knowledgeCopy.manager.subtitle)
    );
    expect(
      screen.getByRole('button', { name: `About ${knowledgeCopy.manager.infoLabel}` })
    ).toHaveAccessibleDescription(knowledgeCopy.manager.info);
    expect(screen.queryByText(/^Tip:/)).toBeNull();

    const row = screen.getByRole('option', { name: /Alpha/ }).closest('.biorouter-list-row')!;
    expect(within(row as HTMLElement).queryByText('alpha')).toBeNull();

    await userEvent.click(screen.getByLabelText('More actions for Alpha'));
    expect(
      await screen.findByRole('menuitem', { name: knowledgeCopy.manager.copyId })
    ).toBeInTheDocument();
  });

  // V3-09: the row's ⋯ is a RowActions cluster, so it rests hidden and shows on hover, focus or an
  // open menu like every other list row (the rule is `.br-row-actions` in main.css; jsdom draws no
  // CSS, so this pins the markup the rule hangs on). The switch is state and stays drawn.
  it('draws the row ⋯ as a RowActions cluster, with the switch outside it', () => {
    open();
    const row = screen.getByRole('option', { name: /Alpha/ }).closest('.biorouter-list-row')!;
    const more = within(row as HTMLElement).getByLabelText('More actions for Alpha');
    expect(more.closest('[data-slot="row-actions"]')).not.toBeNull();
    expect(more.closest('.br-row-actions')).not.toBeNull();
    expect(
      within(row as HTMLElement)
        .getByRole('switch')
        .closest('.br-row-actions')
    ).toBeNull();
  });

  // V3-21: an item that opens a dialog or asks first takes the ellipsis, as Skills' Delete… does.
  it('marks the items that open a dialog with an ellipsis', async () => {
    open();
    await userEvent.click(screen.getByLabelText('More actions for Alpha'));
    expect(await screen.findByRole('menuitem', { name: 'Export as .brkb…' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Delete knowledge base…' })).toBeInTheDocument();
    expect(
      screen.getByRole('menuitem', { name: knowledgeCopy.manager.rename })
    ).toBeInTheDocument();
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Export as .brkb…', 'X'],
      [knowledgeCopy.manager.rename, 'R'],
      [knowledgeCopy.manager.copyId, 'I'],
      ['Delete knowledge base…', 'Backspace'],
    ]);
  });

  // Picking a primary used to close the palette, which made the selector feel
  // like a radio group over a single-active model. The MANAGER is a place you
  // stay — the picker (§4.1) is the surface that closes.
  it('makes a base primary without closing the dialog', async () => {
    open();
    await userEvent.click(screen.getByText('Beta'));
    expect(mocks.setPrimaryKbId).toHaveBeenCalledWith('beta');
    expect(mocks.onOpenChange).not.toHaveBeenCalledWith(false);
  });

  it('marks the primary', () => {
    open();
    expect(screen.getByText('Primary')).toBeInTheDocument();
  });

  // Issue #56 DR-18. The manager is a switch too, so the tier has to be legible
  // BEFORE the user switches — a badge only on the base you already chose tells
  // you what you did, not what you are about to do.
  it('the tier is visible before the user switches to a base', () => {
    open();
    const priv = screen.getByRole('option', { name: /Alpha/ });
    const pub = screen.getByRole('option', { name: /Beta/ });
    expect(within(priv).getByText(/Private/)).toBeInTheDocument();
    // Public is the ordinary state and carries no badge, so the private one
    // reads as a marking rather than as a label everything wears.
    expect(within(pub).queryByText(/Private/)).toBeNull();
  });

  // §4.12 #9. The hand-rolled centred sentence this replaced is one of the
  // seven that made the section read thinner than its siblings.
  it('answers a search that matches nothing with the EmptyState primitive', async () => {
    open();
    await userEvent.type(screen.getByTestId('knowledge-kb-search'), 'nothing-matches-this');
    expect(screen.getByText('No knowledge bases match')).toBeInTheDocument();
    expect(screen.queryByRole('option')).toBeNull();
  });

  // ROWS-3: a destructive control never sits visible in a hover cluster. Delete
  // lives behind the row's one `⋯` overflow.
  it('keeps delete behind the row overflow', () => {
    open();
    expect(screen.queryByLabelText('Delete Alpha')).toBeNull();
    expect(screen.getByLabelText('More actions for Alpha')).toBeInTheDocument();
  });

  /**
   * R-07. A row packed 5 focusable controls and up to 12 visual objects into a
   * 40 x 582px box, reserving a fixed 160px cluster at its end — a 40px switch,
   * three 32px icon buttons and three 8px gaps — before the name column got
   * anything. Export and rename join the menu that was already there.
   */
  it('reserves ONE overflow control per row, not three icon buttons', () => {
    open();
    const row = screen.getByRole('option', { name: /Alpha/ }).closest('.biorouter-list-row')!;
    expect(within(row as HTMLElement).queryByLabelText(/Export Alpha/)).toBeNull();
    expect(within(row as HTMLElement).queryByLabelText(/Rename Alpha/)).toBeNull();
    // The switch and the one overflow are what remain.
    expect(within(row as HTMLElement).getByRole('switch')).toBeInTheDocument();
    expect(within(row as HTMLElement).getByLabelText('More actions for Alpha')).toBeInTheDocument();
  });

  /**
   * Two facts were each drawn twice: membership as a switch AND a
   * "Not in this chat" badge, primary as a `PRIMARY` badge AND a row-wide
   * `tint-selected` fill. The badge survives and the tint does not — D-15 makes
   * focus a SURFACE shift, so a row tint competes with the focus surface of
   * every control inside the row.
   */
  it('states membership and primary exactly once each', () => {
    open();
    expect(screen.queryByText('Not in this chat')).toBeNull();
    const primary = screen.getByRole('option', { selected: true }).closest('.biorouter-list-row')!;
    expect(within(primary as HTMLElement).getByText(/Primary/i)).toBeInTheDocument();
    expect((primary as HTMLElement).className).not.toContain('tint-selected');
  });

  /**
   * V3-R4-3, the rename card. "Enter a name." was a bare 14px line under the strip with no danger
   * edge and no `aria-invalid`, and focus stayed on Save. It is the field's own error now.
   */
  describe('renaming with an empty name', () => {
    async function startRename() {
      const user = userEvent.setup();
      open();
      await user.click(screen.getByLabelText('More actions for Alpha'));
      await user.click(await screen.findByRole('menuitem', { name: knowledgeCopy.manager.rename }));
      const input = await screen.findByTestId('knowledge-kb-name-input');
      return { user, input };
    }

    it('says so on the field, marks it invalid, and puts the caret in it', async () => {
      const { user, input } = await startRename();
      await user.clear(input);
      await user.click(screen.getByTestId('knowledge-kb-submit'));

      const alert = await screen.findByRole('alert');
      expect(alert).toHaveTextContent(knowledgeCopy.format.nameRequired);
      expect(alert.closest('[data-slot="field-error"]')!.className).toMatch(/\btext-supporting\b/);
      expect(input).toHaveAttribute('aria-invalid', 'true');
      expect(input).toHaveAccessibleDescription(knowledgeCopy.format.nameRequired);
      expect(input).toHaveFocus();
      // The card is named by its label, which points at the input.
      expect(input).toHaveAccessibleName('Rename "Alpha"');
    });

    // Ruling 22 (FR-R3-3), the sibling of V3-R9-4: Save is coral while it can act, neutral and
    // still pressable once the name is emptied (its click only names the missing field).
    it('draws Save coral while the name can be saved and neutral once it is emptied', async () => {
      const { user, input } = await startRename();
      const save = screen.getByTestId('knowledge-kb-submit');
      expect(save.classList.contains('bg-background-accent')).toBe(true);
      expect(save.classList.contains('br-fill-rest')).toBe(false);

      await user.clear(input);
      expect(save.classList.contains('br-fill-rest')).toBe(true);
      expect(save.classList.contains('bg-background-accent')).toBe(false);
      expect(save).toBeEnabled();
      await user.click(save);
      expect(await screen.findByRole('alert')).toHaveTextContent(knowledgeCopy.format.nameRequired);

      await user.type(input, 'A');
      expect(save.classList.contains('bg-background-accent')).toBe(true);
    });

    it('clears the message when the person types, and Enter asks the same way', async () => {
      const { user, input } = await startRename();
      await user.clear(input);
      await user.type(input, '{Enter}');
      expect(await screen.findByRole('alert')).toHaveTextContent(knowledgeCopy.format.nameRequired);

      await user.type(input, 'A');
      expect(screen.queryByRole('alert')).toBeNull();
      expect(input).not.toHaveAttribute('aria-invalid');
    });
  });
});
