import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ContextsSection } from './ContextsSection';
import { CONTEXTS, contextConfigKey } from './contexts';

const mockUpsert = vi.fn();
let mockConfig: Record<string, unknown> = {};

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ config: mockConfig, upsert: mockUpsert }),
}));

const catalog = vi.hoisted(() => ({ fetch: vi.fn() }));
vi.mock('../../skills/useSkillCatalog', () => ({
  fetchSkillCatalog: (...a: unknown[]) => catalog.fetch(...a),
}));

describe('ContextsSection', () => {
  beforeEach(() => {
    mockConfig = {};
    mockUpsert.mockReset();
    mockUpsert.mockResolvedValue(undefined);
    // A catalog that states no credit: the rows read as they did before credits.
    catalog.fetch.mockReset();
    catalog.fetch.mockResolvedValue({ generation: 1, roots: [], skills: [], bundles: [] });
  });

  // The owner's rule of 2026-11-27: every built-in says where it came from, in the words its
  // own front matter states (the daemon's catalog), as the help's second sentence.
  it("adds each built-in's own credit line to its help", async () => {
    const MADE = 'Made by the Baranzini Lab (Wanjun Gu, UCSF).';
    const IDEAS =
      'Made by the Baranzini Lab (Wanjun Gu, UCSF), with ideas from skill-creator (Anthropic).';
    const row = (name: string, credit: string, builtin = true) => ({
      name,
      description: '',
      slug: name,
      directory: `/s/${name}`,
      sourceRoot: '/s',
      source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
      bundle: null,
      builtin,
      state: {
        machineEnabled: true,
        session: 'default',
        sessionViaBundle: false,
        hiddenContext: true,
        effective: true,
      },
      credit,
    });
    catalog.fetch.mockResolvedValue({
      generation: 1,
      roots: [],
      skills: [row('office-word', MADE), row('develop-biorouter-skill', IDEAS)],
      bundles: [
        {
          ...row('knowledge-bases', MADE),
          displayName: 'knowledge-bases',
          skills: [],
          package: null,
        },
      ],
    });
    render(<ContextsSection />);
    const word = CONTEXTS.find((c) => c.id === 'office-word')!;
    await waitFor(() =>
      expect(screen.getByRole('switch', { name: word.label })).toHaveAccessibleDescription(
        `${word.description} ${MADE}`
      )
    );
    const skill = CONTEXTS.find((c) => c.id === 'develop-biorouter-skill')!;
    expect(screen.getByRole('switch', { name: skill.label })).toHaveAccessibleDescription(
      `${skill.description} ${IDEAS}`
    );
    const knowledge = CONTEXTS.find((c) => c.id === 'knowledge-bases')!;
    expect(screen.getByRole('switch', { name: knowledge.label })).toHaveAccessibleDescription(
      `${knowledge.description} ${MADE}`
    );
    // A context the catalog states no credit for keeps its help as it was.
    const pdf = CONTEXTS.find((c) => c.id === 'office-pdf')!;
    expect(screen.getByRole('switch', { name: pdf.label })).toHaveAccessibleDescription(
      pdf.description
    );
  });

  // Default ON, and absence means on: these load today and always have. Multiplex ships off.
  it('shows every context but Multiplex on until a stored value says otherwise', () => {
    render(<ContextsSection />);
    const switches = screen.getAllByRole('switch');
    expect(switches).toHaveLength(CONTEXTS.length);
    expect(switches.filter((each) => each.getAttribute('aria-checked') === 'false')).toEqual([
      screen.getByRole('switch', { name: 'Multiplex' }),
    ]);
  });

  it('names each switch by its row label and describes it with the row help', () => {
    const { container } = render(<ContextsSection />);
    for (const { label, description } of CONTEXTS) {
      expect(screen.getByRole('switch', { name: label })).toHaveAccessibleDescription(description);
    }
    expect(screen.queryByRole('switch', { name: /toggle/i })).toBeNull();
    // One line per row: no description paragraph.
    expect(container.querySelectorAll('p')).toHaveLength(0);
  });

  // V4-20: the biorouter row's glyph was named "About About Biorouter".
  it('names each help glyph for its row, never "About About …"', () => {
    render(<ContextsSection />);
    for (const { label } of CONTEXTS) {
      expect(screen.getByRole('button', { name: `About ${label}` })).toBeInTheDocument();
    }
    expect(screen.queryByRole('button', { name: /About about/i })).toBeNull();
  });

  it('says "loaded only for … tasks" in the section header, not on every office row', () => {
    for (const { description } of CONTEXTS) {
      expect(description).not.toMatch(/loaded only/i);
    }
  });

  it('reads a stored false as off and writes the plain config key on a toggle', async () => {
    mockConfig = { [contextConfigKey('office-pdf')]: false };
    render(<ContextsSection />);

    const pdf = screen.getByRole('switch', { name: 'PDF documents' });
    expect(pdf).not.toBeChecked();
    fireEvent.click(pdf);
    await waitFor(() =>
      expect(mockUpsert).toHaveBeenCalledWith(contextConfigKey('office-pdf'), true, false)
    );
  });
});
