import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { client } from '../../../../api/client.gen';
import { resetPackageIconsForTests } from '../../../../utils/packageIcons';
import type { FixedExtensionEntry } from '../../../ConfigContext';
import ExtensionItem from './ExtensionItem';
import { EXTENSION_ROW_COPY as COPY } from '../copy';
import { loadRegistry } from '../../../baam/registry';
import { rememberPrivateExtensionKeys } from '../../../baam/privateSet';
import { menuKeys } from '../../../../test/menuKeys';

const builtin = {
  type: 'builtin',
  name: 'example',
  display_name: 'Example',
  description: 'Example extension',
  enabled: true,
} as FixedExtensionEntry;

const external = {
  type: 'stdio',
  name: 'spokeagent',
  description: 'SPOKE graph',
  cmd: 'uv',
  args: ['run', '--directory', '/home/me/.config/biorouter/extensions/spokeagent', 'main.py'],
  enabled: true,
} as FixedExtensionEntry;

describe('ExtensionItem', () => {
  it('shows an optimistic disabled state while the toggle request is pending', () => {
    const pending = new Promise<boolean>(() => undefined);

    render(<ExtensionItem extension={builtin} onToggle={vi.fn(() => pending)} />);
    const toggle = screen.getByRole('switch', { name: 'Example' });

    fireEvent.click(toggle);

    expect(toggle).toHaveAttribute('aria-checked', 'false');
    expect(toggle).toBeDisabled();
  });

  it('names its switch by the row title, whatever the state', () => {
    // Spec 2.6: a switch is named by the visible label, never "Toggle …" or "Enable …", and the
    // name does not change when the state does (the state is aria-checked).
    const { rerender } = render(<ExtensionItem extension={external} onToggle={vi.fn()} />);
    const on = screen.getByRole('switch', { name: 'SPOKE Knowledge Graph' });
    expect(on).toHaveAttribute('aria-checked', 'true');

    rerender(<ExtensionItem extension={{ ...external, enabled: false }} onToggle={vi.fn()} />);
    const off = screen.getByRole('switch', { name: 'SPOKE Knowledge Graph' });
    expect(off).toHaveAttribute('aria-checked', 'false');
    expect(screen.queryByRole('switch', { name: /toggle|enable/i })).toBeNull();
  });

  it('is a title line and one muted line: no command, no source path', () => {
    const { container } = render(<ExtensionItem extension={external} onToggle={vi.fn()} />);

    // The command line moved into the Configure dialog, where it is edited.
    expect(screen.queryByText(/uv run/)).toBeNull();
    expect(container.textContent).not.toContain('/home/me');
    const secondary = container.querySelectorAll('.br-ext-secondary');
    expect(secondary).toHaveLength(1);
    expect(secondary[0]).toHaveTextContent('SPOKE graph');
  });

  it('keeps the description and the provenance sentence on the one muted line', async () => {
    // No `window.electron`, so this is the snapshot bundled with the app: the provenance a person
    // reads must not depend on the network being up.
    const catalog = await loadRegistry();
    const { container } = render(
      <ExtensionItem extension={external} onToggle={vi.fn()} catalog={catalog} />
    );

    const secondary = container.querySelector('.br-ext-secondary') as HTMLElement;
    expect(within(secondary).getByText('SPOKE graph')).toHaveClass('br-ext-description');
    // §13.5, verbatim, visible: a privacy disclosure is text, not help.
    expect(
      within(secondary).getByText('Public: published on the Biorouter marketplace')
    ).toHaveClass('br-ext-provenance');
    expect(container.querySelectorAll('.br-ext-secondary')).toHaveLength(1);
  });

  /**
   * Icons belong to the makers: a row draws the icon its extension ships, Biorouter's own
   * included, or the Puzzle. The app picks no picture by an extension's name, and until the
   * daemon answers the row keeps an empty place of the mark's size.
   */
  describe('its mark', () => {
    const path = 'M2 2L14 14';
    // A window that has just opened: the rows above were drawn with no daemon to ask.
    beforeEach(resetPackageIconsForTests);
    afterEach(() => {
      resetPackageIconsForTests();
      client.setConfig({ headers: { 'X-Secret-Key': null } });
      vi.unstubAllGlobals();
    });

    it('is its own icon, or the Puzzle, and nothing before the daemon answers', async () => {
      let send: (response: Response) => void = () => {};
      client.setConfig({ headers: { 'X-Secret-Key': 'test' } });
      vi.stubGlobal(
        'fetch',
        vi.fn(() => new Promise<Response>((resolve) => (send = resolve)))
      );
      const row = (extension: FixedExtensionEntry) =>
        render(<ExtensionItem extension={extension} onToggle={vi.fn()} />).container;
      const rows = [
        row({ ...builtin, name: 'knowledge', display_name: 'Knowledge' } as FixedExtensionEntry),
        row(external),
        row({ ...builtin, name: 'developer', display_name: 'Developer' } as FixedExtensionEntry),
      ];
      for (const container of rows) {
        const place = container.querySelector('.br-ext-glyph') as HTMLElement;
        expect(place.tagName).toBe('SPAN');
        expect(place).toBeEmptyDOMElement();
        expect(place).toHaveStyle({ width: '16px', height: '16px', visibility: 'hidden' });
      }
      await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));

      await act(async () =>
        send(
          Response.json({
            revision: '1',
            extensions: { knowledge: { color: '#82508e', marks: [{ d: path, stroke: 0 }] } },
          })
        )
      );
      const [own, ...none] = rows;
      await waitFor(() =>
        expect(own.querySelector('svg.br-ext-glyph path')).toHaveAttribute('d', path)
      );
      // Not the family glyph Biorouter once chose for a built-in by its name.
      for (const container of none) {
        expect(container.querySelector('svg.br-ext-glyph.lucide-puzzle')).not.toBeNull();
        expect(container.querySelector('.br-icon-code, .br-icon-knowledge')).toBeNull();
      }
    });
  });

  it('puts the built-in provenance sentence in the privacy badge help, not on the row', () => {
    const { container } = render(<ExtensionItem extension={builtin} onToggle={vi.fn()} />);

    // Not a visible line…
    expect(container.querySelector('.br-ext-provenance')).toBeNull();
    // …but still in the page, and the badge's trigger is described by it.
    expect(screen.getByText(/built into Biorouter/i)).toHaveClass('sr-only');
    const trigger = container.querySelector('.br-ext-badge-target') as HTMLElement;
    expect(trigger).toHaveAccessibleDescription(COPY.builtInProvenance);
    expect(trigger).toHaveAttribute('tabindex', '0');
  });

  it('qualifies a learned tier without disabling the switch', ({ onTestFinished }) => {
    rememberPrivateExtensionKeys(['studyreader']);
    onTestFinished(() => localStorage.clear());
    const { rerender } = render(
      <ExtensionItem
        extension={{ ...external, name: 'Study Reader' }}
        onToggle={vi.fn()}
        defaultProvider={{ name: 'Anthropic', tier: 'public' }}
      />
    );

    expect(screen.getByTestId('privacy-badge')).toHaveTextContent('Private · unverified');
    expect(screen.queryByText(COPY.unavailable)).toBeNull();
    expect(screen.getByText('Public default model')).toHaveAccessibleDescription(
      /Anthropic.*confirm that access is limited to private models/
    );
    expect(screen.getByRole('switch')).toBeEnabled();

    rerender(<ExtensionItem extension={{ ...builtin, name: 'studyreader' }} onToggle={vi.fn()} />);
    expect(screen.queryByText(COPY.builtInProvenance)).toBeNull();
    expect(screen.getByTestId('privacy-badge')).toHaveTextContent('Private · unverified');
  });

  it('states a refused pairing as a visible warning badge with the full sentence as its help', () => {
    render(
      <ExtensionItem
        extension={{ ...external, name: 'ucsfomopagent' } as FixedExtensionEntry}
        onToggle={vi.fn()}
        defaultProvider={{ name: 'Anthropic', tier: 'public' }}
      />
    );

    const badge = screen.getByText(COPY.unavailable);
    expect(badge).toBeVisible();
    expect(badge).toHaveAccessibleDescription(COPY.unavailableHelp(true, 'Anthropic'));
    expect(badge).toHaveAccessibleDescription(/default model is public/);
  });

  it('opens Configure… and Remove… from its ⋯ menu, and only for an extension that can be removed', async () => {
    const user = userEvent.setup({ delay: null });
    const onConfigure = vi.fn();
    const onRemove = vi.fn();
    render(
      <ExtensionItem
        extension={external}
        onToggle={vi.fn()}
        onConfigure={onConfigure}
        onRemove={onRemove}
      />
    );

    // Named for its row, so a list of twelve is not twelve buttons called "More actions".
    const more = COPY.moreActionsNamed('SPOKE Knowledge Graph');
    expect(more).toBe('More actions for SPOKE Knowledge Graph');
    await user.click(screen.getByRole('button', { name: more }));
    await user.click(await screen.findByRole('menuitem', { name: COPY.configure }));
    expect(onConfigure).toHaveBeenCalledWith(external);

    await user.click(screen.getByRole('button', { name: more }));
    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      [COPY.configure, 'F'],
      [COPY.remove, 'Backspace'],
    ]);
    await user.keyboard('{Backspace}');
    expect(onRemove).toHaveBeenCalledWith(external);
  });

  it('offers a built-in only Configure…, and a bundled one no menu at all', async () => {
    const user = userEvent.setup({ delay: null });
    const { unmount } = render(
      <ExtensionItem
        extension={builtin}
        onToggle={vi.fn()}
        onConfigure={vi.fn()}
        onRemove={vi.fn()}
      />
    );
    await user.click(screen.getByRole('button', { name: COPY.moreActionsNamed('Example') }));
    expect(await screen.findByRole('menuitem', { name: COPY.configure })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: COPY.remove })).toBeNull();
    unmount();

    render(
      <ExtensionItem
        extension={{ ...external, bundled: true } as FixedExtensionEntry}
        onToggle={vi.fn()}
        onConfigure={vi.fn()}
        onRemove={vi.fn()}
      />
    );
    expect(screen.queryByRole('button', { name: /^More actions/ })).toBeNull();
  });
});
