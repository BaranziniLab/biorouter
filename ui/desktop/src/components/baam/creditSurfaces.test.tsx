/**
 * Every surface that draws a BAAM item's credit, with the words the BAAM page uses
 * (`credits.ts`): the Browse rows, an installed skill's row and menu, a bundle's open
 * area, an installed extension's row and its Configure dialog. And the one rule all of
 * them share: a credit value reaches the page as text, never as markup.
 */
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { CreditLine, CreditTip } from './CreditTip';
import { MarketplaceRow } from './MarketplaceDialog';
import { CREDITS_COPY } from './copy';
import { readCreditsDocument, type CreditsView, type ItemCredit } from './credits';
import bundled from './credits.fallback.json';
import { loadRegistry } from './registry';
import SkillItem from '../skills/SkillItem';
import { SKILLS_COPY } from '../skills/copy';
import ExtensionItem from '../settings/extensions/subcomponents/ExtensionItem';
import ExtensionModal from '../settings/extensions/modal/ExtensionModal';
import type { FixedExtensionEntry } from '../ConfigContext';
import type { CatalogSkill } from '../../api';
import { extensionToFormData } from '../settings/extensions/utils';

const CURATED = 'Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.';
const MADE = 'Made by the Baranzini Lab (Wanjun Gu, UCSF).';
const credit: ItemCredit = { line: MADE, curator: CURATED };
const HOSTILE = '<img src=x onerror="window.__pwned=1"> <script>window.__pwned=2</script> & co.';

function tipOf(name: string) {
  return screen.getByRole('button', { name: `About ${CREDITS_COPY.tipLabel(name)}` });
}

describe('CreditTip and CreditLine', () => {
  it('holds the line and the curator, as the InfoTip help a screen reader hears', () => {
    render(<CreditTip credit={credit} name="CDWAgent" />);
    expect(tipOf('CDWAgent')).toHaveAccessibleDescription(`${MADE} ${CURATED}`);
  });

  it('draws nothing for an item with no known credit', () => {
    const { container } = render(<CreditTip credit={null} name="x" />);
    expect(container).toBeEmptyDOMElement();
  });

  it('renders a credit value as text, never as markup', () => {
    const hostile: ItemCredit = { line: HOSTILE, curator: HOSTILE };
    const { container } = render(
      <>
        <CreditTip credit={hostile} name="evil" />
        <CreditLine credit={hostile} name="evil" />
      </>
    );
    expect(container.querySelector('img, script')).toBeNull();
    expect(document.querySelector('img, script')).toBeNull();
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
    expect(screen.getByText(HOSTILE, { selector: '[data-credit-line]' })).toBeInTheDocument();
    expect(tipOf('evil')).toHaveAccessibleDescription(`${HOSTILE} ${HOSTILE}`);
  });

  it('shows a line with the curator in an InfoTip beside it', () => {
    render(<CreditLine credit={credit} name="single-cell" />);
    expect(screen.getByText(MADE, { exact: false })).toHaveAttribute('data-credit-line');
    expect(
      screen.getByRole('button', { name: `About ${CREDITS_COPY.curatorLabel('single-cell')}` })
    ).toHaveAccessibleDescription(CURATED);
  });
});

describe('a Browse row', () => {
  // The glyph sits on the name's line, right after the meta, as on every other credit surface
  // (a 14px glyph after a label, `ui/info-tip.tsx`), and never inside the label or the control
  // that toggles the checkbox.
  it('puts the credit InfoTip on the title line, after the meta, outside any label', () => {
    render(
      <MarketplaceRow
        as="label"
        title="PHI De-identification"
        meta="User-invocable"
        description="De-identifies clinical tables"
        credit={credit}
        leading={<input type="checkbox" aria-label="PHI De-identification" />}
      />
    );
    const tip = tipOf('PHI De-identification');
    expect(tip.closest('label')).toBeNull();
    const row = tip.closest('[data-marketplace-row]') as HTMLElement;
    expect(row.tagName).toBe('DIV');
    const meta = within(row).getByText('User-invocable');
    expect(meta.nextElementSibling).toBe(tip);
    const title = within(row).getByText('PHI De-identification');
    expect(title.parentElement?.contains(tip)).toBe(true);
  });

  it('puts the glyph after the name and badges when the row has no meta', () => {
    render(
      <MarketplaceRow
        title="CDWAgent"
        badges={<span data-testid="badge">Private</span>}
        credit={credit}
        trailing={<button type="button">Add</button>}
      />
    );
    expect(screen.getByTestId('badge').nextElementSibling).toBe(tipOf('CDWAgent'));
  });

  it('toggles the checkbox from the text and the row, never from the glyph or its tip', async () => {
    const onChange = vi.fn();
    render(
      <MarketplaceRow
        as="label"
        title="PHI De-identification"
        meta="User-invocable"
        description="De-identifies clinical tables"
        credit={credit}
        leading={<input type="checkbox" aria-label="PHI De-identification" onChange={onChange} />}
      />
    );
    const user = userEvent.setup();
    const row = tipOf('PHI De-identification').closest('[data-marketplace-row]') as HTMLElement;
    await user.click(within(row).getByText('PHI De-identification'));
    expect(onChange).toHaveBeenCalledTimes(1);
    await user.click(within(row).getByText('De-identifies clinical tables'));
    expect(onChange).toHaveBeenCalledTimes(2);
    await user.click(row);
    expect(onChange).toHaveBeenCalledTimes(3);
    // The box itself toggles once, not once for the box and again for the row.
    await user.click(within(row).getByRole('checkbox'));
    expect(onChange).toHaveBeenCalledTimes(4);

    await user.click(tipOf('PHI De-identification'));
    expect(onChange).toHaveBeenCalledTimes(4);
    // A press on the kept tip, which React's tree carries to the row through the portal.
    const content = await waitFor(() => {
      const node = document.querySelector('[data-slot="info-tip-content"]');
      if (!node) throw new Error('tip not open');
      return node as HTMLElement;
    });
    await user.click(content);
    expect(onChange).toHaveBeenCalledTimes(4);
  });

  it('toggles nothing from a disabled row', async () => {
    const onChange = vi.fn();
    render(
      <MarketplaceRow
        as="label"
        disabled
        title="Installed skill"
        leading={
          <input type="checkbox" aria-label="Installed skill" disabled onChange={onChange} />
        }
      />
    );
    await userEvent.setup().click(screen.getByText('Installed skill'));
    expect(onChange).not.toHaveBeenCalled();
  });

  it('shows no glyph until a credit is known', () => {
    render(<MarketplaceRow title="Alpha" meta="Acme" />);
    expect(screen.queryByTestId('credit-tip')).toBeNull();
  });
});

function catalogSkill(overrides: Partial<CatalogSkill> = {}): CatalogSkill {
  return {
    name: 'phi-deidentification',
    description: 'De-identifies clinical tables',
    slug: 'phi-deidentification',
    directory: '/skills/phi-deidentification',
    sourceRoot: '/skills',
    source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
    bundle: null,
    builtin: false,
    state: {
      machineEnabled: true,
      session: 'default',
      sessionViaBundle: false,
      hiddenContext: false,
      effective: true,
    },
    ...overrides,
  };
}

describe('an installed skill row', () => {
  it('shows its credit after its name and offers Show provenance when it has a record', async () => {
    const onShowProvenance = vi.fn();
    render(
      <SkillItem
        skill={catalogSkill()}
        enabled
        onOpen={vi.fn()}
        onShare={vi.fn()}
        onToggle={vi.fn()}
        credit={credit}
        onShowProvenance={onShowProvenance}
      />
    );
    expect(tipOf('phi-deidentification')).toHaveAccessibleDescription(`${MADE} ${CURATED}`);
    const user = userEvent.setup();
    await user.click(
      screen.getByRole('button', { name: SKILLS_COPY.moreActionsNamed('phi-deidentification') })
    );
    await user.click(await screen.findByRole('menuitem', { name: CREDITS_COPY.showProvenance }));
    expect(onShowProvenance).toHaveBeenCalledTimes(1);
  });

  it('offers no Show provenance without a record', async () => {
    render(
      <SkillItem
        skill={catalogSkill()}
        enabled
        onOpen={vi.fn()}
        onShare={vi.fn()}
        onToggle={vi.fn()}
      />
    );
    const user = userEvent.setup();
    await user.click(
      screen.getByRole('button', { name: SKILLS_COPY.moreActionsNamed('phi-deidentification') })
    );
    await screen.findByRole('menu');
    expect(screen.queryByRole('menuitem', { name: CREDITS_COPY.showProvenance })).toBeNull();
  });
});

const spoke = {
  type: 'stdio',
  name: 'spokeagent',
  description: 'SPOKE graph',
  cmd: 'uv',
  args: ['run', 'main.py'],
  enabled: true,
} as FixedExtensionEntry;

describe('an installed extension', () => {
  const credits = readCreditsDocument(bundled) as CreditsView;

  it("shows the BAAM line for the registry entry its name resolves to, in the page's words", async () => {
    const catalog = await loadRegistry();
    render(
      <ExtensionItem extension={spoke} onToggle={vi.fn()} catalog={catalog} credits={credits} />
    );
    const entry = catalog.registry.extensions.find((e) => e.id.startsWith('spokeagent'));
    const line = credits.extensions[entry!.id].line;
    expect(tipOf('SPOKEAgent')).toHaveAccessibleDescription(`${line} ${CURATED}`);
  });

  it('shows nothing before the credits arrive, and nothing for a built-in', async () => {
    const catalog = await loadRegistry();
    const { rerender } = render(
      <ExtensionItem extension={spoke} onToggle={vi.fn()} catalog={catalog} credits={null} />
    );
    expect(screen.queryByTestId('credit-tip')).toBeNull();
    rerender(
      <ExtensionItem
        extension={{ ...spoke, type: 'builtin', name: 'developer' } as FixedExtensionEntry}
        onToggle={vi.fn()}
        catalog={catalog}
        credits={credits}
      />
    );
    expect(screen.queryByTestId('credit-tip')).toBeNull();
  });

  it('shows the line in its Configure dialog, with the curator as the InfoTip', () => {
    render(
      <ExtensionModal
        title="Configure"
        initialData={extensionToFormData(spoke)}
        onClose={vi.fn()}
        onSubmit={vi.fn()}
        submitLabel="Save"
        modalType="edit"
        credit={credit}
      />
    );
    expect(screen.getByText(MADE, { exact: false })).toHaveAttribute('data-credit-line');
    expect(
      screen.getByRole('button', { name: `About ${CREDITS_COPY.curatorLabel('spokeagent')}` })
    ).toHaveAccessibleDescription(CURATED);
  });
});
