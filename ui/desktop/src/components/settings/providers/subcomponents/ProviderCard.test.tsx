import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { ProviderDetails } from '../../../../api';
import { TooltipProvider } from '../../../ui/Tooltip';
import { ProviderCard } from './ProviderCard';
import { catalogCopy } from '../copy';

function provider(configured: boolean): ProviderDetails {
  return {
    name: 'versa_azure',
    is_configured: configured,
    metadata: {
      name: 'versa_azure',
      display_name: 'Versa API Azure',
      description: 'A description long enough that the row truncates it in a narrow window',
      default_model: 'gpt-5.5',
      known_models: [],
      model_doc_link: '',
      config_keys: [],
    },
  } as unknown as ProviderDetails;
}

function renderRow(configured: boolean, onConfigure = vi.fn()) {
  render(
    <TooltipProvider>
      <ProviderCard
        provider={provider(configured)}
        onConfigure={onConfigure}
        onLaunch={vi.fn()}
        isOnboarding={false}
      />
    </TooltipProvider>
  );
  return onConfigure;
}

// W2-PRV-4: the Configure button sat at opacity 0 until hovered, so a keyboard
// user tabbed onto an invisible button; and the truncated description's tooltip
// hung off a <p> nothing could focus.
describe('ProviderCard keyboard access', () => {
  it('reveals the hover-only actions while anything in the row has focus', () => {
    renderRow(true);
    const actions = screen.getByTestId('provider-actions-versa_azure');
    // `.br-row-actions` is the shared reveal (main.css): opacity only, on the settings row's
    // hover AND focus-within, and always shown without a hover pointer. jsdom computes no CSS,
    // so what is asserted is the pair of classes that carry it.
    expect(actions).toHaveClass('br-row-actions');
    expect(screen.getByTestId('provider-card-versa_azure')).toHaveClass('biorouter-settings-row');
  });

  it('swaps "Configured" for the action in one cell, so the right edge never moves', () => {
    renderRow(true);
    const status = screen.getByText(catalogCopy.configured);
    const slot = status.closest('.br-row-actions-slot');
    expect(slot, 'the status and the action share the shared reveal cell').not.toBeNull();
    // The status is the cell's `meta` (shown at rest, gives way on hover and focus); the button is
    // the cluster that takes its place.
    expect(status).toHaveClass('br-row-actions-meta');
    expect(slot).toContainElement(screen.getByTestId('provider-actions-versa_azure'));
  });

  // V4-29: first run reveals a row's action the way Settings does (principle 6), so the two
  // surfaces are one list. The row acts on a click there too, so a button at opacity 0 is never
  // the only way in.
  it('reveals the action the same way during first run, and the row itself acts', async () => {
    const user = userEvent.setup();
    const onConfigure = vi.fn();
    const onLaunch = vi.fn();
    const { rerender } = render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(true)}
          onConfigure={onConfigure}
          onLaunch={onLaunch}
          isOnboarding
        />
      </TooltipProvider>
    );
    expect(screen.getByTestId('provider-actions-versa_azure')).toHaveClass('br-row-actions');
    expect(screen.getByText(catalogCopy.configured)).toHaveClass('br-row-actions-meta');
    expect(screen.getByText(catalogCopy.configured).closest('.br-row-actions-slot')).not.toBeNull();

    // A configured provider is used, as its button says: "Use", the verb the open panels use
    // ("Use Claude Code"), named for the row (vision FR-R2-4: it read "Launch").
    const use = screen.getByRole('button', { name: catalogCopy.useRow('Versa API Azure') });
    expect(use).toHaveTextContent(/^Use$/);
    expect(screen.queryByText('Launch')).toBeNull();
    await user.click(screen.getByTestId('provider-card-versa_azure'));
    expect(onLaunch).toHaveBeenCalledTimes(1);
    expect(onConfigure).not.toHaveBeenCalled();
    await user.click(use);
    expect(onLaunch).toHaveBeenCalledTimes(2);

    // One that is not set up is set up, by its row or by the word at its end.
    rerender(
      <TooltipProvider>
        <ProviderCard
          provider={provider(false)}
          onConfigure={onConfigure}
          onLaunch={onLaunch}
          isOnboarding
        />
      </TooltipProvider>
    );
    await user.click(screen.getByTestId('provider-card-versa_azure'));
    expect(onConfigure).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('button', { name: catalogCopy.setUpRow('Versa API Azure') }));
    expect(onConfigure).toHaveBeenCalledTimes(2);
    expect(onLaunch).toHaveBeenCalledTimes(2);
  });

  // FR-R1-5: on first run an expandable row's panel holds the primary ("Use Claude Code",
  // "Download and start", "Connect"); a hover row action beside it was a second verb for one choice.
  it('gives an expandable first-run row no row action, and keeps "Configured" at rest', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(true)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding
          expandable
          expanded
          onToggle={vi.fn()}
        >
          <button type="button">Use it</button>
        </ProviderCard>
      </TooltipProvider>
    );
    expect(screen.queryByTestId('provider-actions-versa_azure')).toBeNull();
    expect(
      screen.queryByRole('button', { name: catalogCopy.useRow('Versa API Azure') })
    ).toBeNull();
    const status = screen.getByText(catalogCopy.configured);
    // Nothing takes its cell, so it does not give way on hover.
    expect(status).not.toHaveClass('br-row-actions-meta');
    expect(screen.getByRole('button', { name: 'Use it' })).toBeInTheDocument();
  });

  it('keeps the action on an expandable row in Settings', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(true)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding={false}
          expandable
          onToggle={vi.fn()}
        />
      </TooltipProvider>
    );
    expect(screen.getByTestId('provider-actions-versa_azure')).toBeInTheDocument();
    expect(screen.getByText(catalogCopy.configured)).toHaveClass('br-row-actions-meta');
  });

  it('is text: no initial tile, and "Configured" is a success dot and a word', () => {
    const { container } = render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(true)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding={false}
        />
      </TooltipProvider>
    );
    expect(screen.queryByText('V')).toBeNull();
    const status = screen.getByText(catalogCopy.configured);
    expect(status.querySelector('[data-slot="status-dot"][data-tone="success"]')).not.toBeNull();
    // The dot is decoration; the word is the status.
    expect(container.querySelector('[data-slot="status-dot"]')).toHaveAttribute('aria-hidden');
  });

  it('names its Configure button for the row, so twenty rows are not twenty "Configure"s', () => {
    renderRow(true);
    const button = screen.getByRole('button', {
      name: catalogCopy.configureRow('Versa API Azure'),
    });
    expect(button).toHaveTextContent(new RegExp(`^${catalogCopy.configure}$`));
  });

  // A row that is not set up had nothing to press until it was hovered, and said "Not set up" in
  // the meantime. Its one action is on show at rest now, in that word's place.
  it('shows Set up at rest on a row that is not set up, and opens what Configure opens', async () => {
    const user = userEvent.setup();
    const onConfigure = renderRow(false);
    const button = screen.getByRole('button', { name: catalogCopy.setUpRow('Versa API Azure') });
    expect(button).toHaveTextContent(/^Set up$/);
    // At rest: outside the cell a hover reveals, and no second button for the same thing.
    expect(button.closest('.br-row-actions')).toBeNull();
    expect(screen.getAllByRole('button')).toEqual([button]);
    expect(screen.queryByText(catalogCopy.configured)).toBeNull();

    // One press is one dialog, not the button's and the row's.
    await user.click(button);
    expect(onConfigure).toHaveBeenCalledTimes(1);
    expect(onConfigure).toHaveBeenCalledWith(expect.objectContaining({ name: 'versa_azure' }));
    button.focus();
    await user.keyboard('{Enter}');
    expect(onConfigure).toHaveBeenCalledTimes(2);
  });

  it('keeps the account menu of a row that is not set up as the one thing a hover reveals', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(false)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding={false}
          menu={[{ label: 'Add another account', action: 'add-account', onSelect: vi.fn() }]}
        />
      </TooltipProvider>
    );
    const revealed = screen.getByTestId('provider-actions-versa_azure');
    expect(within(revealed).getAllByRole('button')).toEqual([
      screen.getByTestId('provider-row-menu-versa_azure'),
    ]);
    expect(screen.getByTestId('provider-set-up-versa_azure').closest('.br-row-actions')).toBeNull();
  });

  // The Models page's chip is the row's status there, so it stands where Set up would.
  it('leaves the row to its page slot where it has one', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(false)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding={false}
          pageSlot={<span>Checking…</span>}
        />
      </TooltipProvider>
    );
    expect(screen.queryByTestId('provider-set-up-versa_azure')).toBeNull();
    expect(screen.getByTestId('provider-actions-versa_azure')).toContainElement(
      screen.getByRole('button', { name: catalogCopy.configureRow('Versa API Azure') })
    );
  });

  /**
   * jsdom lays nothing out, so every size reads 0 and nothing is ever "truncated". These cases
   * stand the description in for a cut-off one: three lines of text in the two its box shows.
   */
  const truncateDescriptions = () => {
    const isDescription = (el: HTMLElement) =>
      el.parentElement?.dataset.testid?.startsWith('provider-description-') ?? false;
    const scroll = vi
      .spyOn(HTMLElement.prototype, 'scrollHeight', 'get')
      .mockImplementation(function (this: HTMLElement) {
        return isDescription(this) ? 48 : 0;
      });
    const client = vi
      .spyOn(HTMLElement.prototype, 'clientHeight', 'get')
      .mockImplementation(function (this: HTMLElement) {
        return isDescription(this) ? 32 : 0;
      });
    return () => {
      scroll.mockRestore();
      client.mockRestore();
    };
  };

  // FR-R1-9: every description was a Tab stop, cut off or not, so the walk was row, description,
  // action for every provider. Only a cut-off one is a stop now; the action carries the full text.
  it('is not a Tab stop when the description fits, and the action is described by it', async () => {
    const user = userEvent.setup();
    renderRow(true);
    expect(screen.getByTestId('provider-description-versa_azure')).not.toHaveAttribute('tabindex');
    await user.tab();
    const configure = screen.getByRole('button');
    expect(configure).toHaveFocus();
    expect(configure).toHaveAccessibleDescription(
      'A description long enough that the row truncates it in a narrow window'
    );
  });

  it('reaches a cut-off description and then Configure by Tab, and Enter opens the dialog', async () => {
    const restore = truncateDescriptions();
    const user = userEvent.setup();
    const onConfigure = renderRow(true);

    await user.tab();
    expect(screen.getByTestId('provider-description-versa_azure')).toHaveFocus();

    await user.tab();
    const configure = screen.getByRole('button');
    expect(configure).toHaveFocus();
    expect(screen.getByTestId('provider-actions-versa_azure')).toContainElement(configure);

    await user.keyboard('{Enter}');
    expect(onConfigure).toHaveBeenCalledTimes(1);
    restore();
  });

  it('opens a cut-off description in a tooltip on keyboard focus', async () => {
    const restore = truncateDescriptions();
    const user = userEvent.setup();
    renderRow(false);
    await user.tab();
    expect(screen.getByTestId('provider-description-versa_azure')).toHaveFocus();
    expect(
      await screen.findByRole('tooltip', {
        name: /A description long enough that the row truncates it/,
      })
    ).toBeInTheDocument();
    restore();
  });

  // FR-R2-7: hovering a line that fits opened the full description over the next row, which for an
  // agent's short line was the daemon's three sentences with `claude` in mono.
  it('opens no tooltip on hover when the line fits', async () => {
    const user = userEvent.setup();
    renderRow(false);
    await user.hover(screen.getByTestId('provider-description-versa_azure'));
    await new Promise((resolve) => setTimeout(resolve, 700));
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it("opens no tooltip over an agent's short line, which fits, and keeps the sentence for a screen reader", async () => {
    const user = userEvent.setup();
    const agent = {
      ...provider(false),
      metadata: {
        ...provider(false).metadata,
        description: 'Uses your installed `claude` command. No API key. Requires the CLI.',
      },
    } as unknown as ProviderDetails;
    render(
      <TooltipProvider>
        <ProviderCard
          provider={agent}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding
          expandable
          onToggle={vi.fn()}
          summary="Your plan · no API key"
        />
      </TooltipProvider>
    );
    await user.hover(screen.getByTestId('provider-description-versa_azure'));
    await new Promise((resolve) => setTimeout(resolve, 700));
    expect(screen.queryByRole('tooltip')).toBeNull();
    expect(screen.getByTestId('provider-row-toggle-versa_azure')).toHaveAccessibleDescription(
      'Uses your installed claude command. No API key. Requires the CLI.'
    );
  });

  it('shows a cut-off line in full, in one face, with no mono run', async () => {
    const restore = truncateDescriptions();
    const user = userEvent.setup();
    const agent = {
      ...provider(false),
      metadata: {
        ...provider(false).metadata,
        description: 'Uses your installed `claude` command. No API key. Requires the CLI.',
      },
    } as unknown as ProviderDetails;
    render(
      <TooltipProvider>
        <ProviderCard
          provider={agent}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding
          expandable
          onToggle={vi.fn()}
          summary="Your plan · no API key"
        />
      </TooltipProvider>
    );
    await user.hover(screen.getByTestId('provider-description-versa_azure'));
    const tip = await screen.findByRole('tooltip', { name: 'Your plan · no API key' });
    expect(tip).toBeInTheDocument();
    expect(document.querySelector('[data-slot="tooltip-content"] code')).toBeNull();
    restore();
  });

  it('describes an agent row by the daemon sentence its short line stands in for', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(false)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding
          expandable
          onToggle={vi.fn()}
          summary="Your plan · no API key"
        />
      </TooltipProvider>
    );
    const toggle = screen.getByTestId('provider-row-toggle-versa_azure');
    expect(toggle).toHaveTextContent('Your plan · no API key');
    expect(toggle).toHaveAccessibleDescription(
      'A description long enough that the row truncates it in a narrow window'
    );
    // Named by the title and the short line only (vision FR-R4-3): the sentence it describes
    // itself with sat inside the button as sr-only text, so the name carried it too and a screen
    // reader read it twice.
    expect(toggle).toHaveAccessibleName('Versa API Azure Your plan · no API key');
    expect(toggle.textContent).not.toContain('A description long enough');
  });

  it('keeps the daemon sentence beside a click-to-configure row, describing its action', () => {
    render(
      <TooltipProvider>
        <ProviderCard
          provider={provider(false)}
          onConfigure={vi.fn()}
          onLaunch={vi.fn()}
          isOnboarding={false}
          summary="UCSF gateway · API key"
        />
      </TooltipProvider>
    );
    const action = screen.getByRole('button', { name: /^Set up / });
    expect(action).toHaveAccessibleDescription(
      'A description long enough that the row truncates it in a narrow window'
    );
  });
});
