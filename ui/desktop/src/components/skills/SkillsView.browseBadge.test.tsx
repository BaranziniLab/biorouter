/**
 * Browse skills must agree with what is on disk — for a BUNDLE too.
 *
 * A single skill installs under its SKILL.md frontmatter name
 * (`plan::single_plan`), so `scientific-research` on disk matched the registry
 * id `scientific-research` and rendered INSTALLED. A bundle archive declares no
 * name, so the importer fell back to the staged archive's stem — and the
 * renderer staged every download as `<12 hex nonce>-<asset>.zip`. The
 * marketplace's `single-cell` therefore landed in
 * `~/.config/biorouter/skills/d92c1c985d54-single-cell/`, matched no registry
 * id, kept its checkbox, and could be installed again on every visit.
 *
 * ⚠ **Rendered through BOTH real components, not through a set handed to the
 * modal.** The defect lives in the wiring between them: `SkillsView` builds the
 * installed-name set from the catalog and `BrowseSkillsModal` tests registry ids
 * against it. A test that constructed the set itself would assert the fix
 * against its own copy of the rule and pass whatever the view does — so nothing
 * here is mocked between the catalog the daemon serves and the badge, and the
 * only mock in that path is `loadRegistry`, which is a network fetch.
 */
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import SkillsView from './SkillsView';
import { SKILLS_COPY } from './copy';
import { BROWSE_SKILLS_COPY } from '../baam/copy';
import bundledCredits from '../baam/credits.fallback.json';
import { readCreditsDocument, registryCredit } from '../baam/credits';
import { FALLBACK_REGISTRY } from '../baam/registry';
import { CARD_COPY } from '../library/copy';
import { CURATOR, fact, madeBy } from '../library/cardTestHelpers';
import { marketplaceDetails } from './MarketplaceSkillDetails';
import type { CatalogBundle, CatalogSkill, CatalogView } from '../../api';

const mocks = vi.hoisted(() => ({
  skillCatalogHandler: vi.fn(),
  upsert: vi.fn(),
  refreshSkillCatalog: vi.fn(),
  setSessionSkills: vi.fn(),
  removeSkillPackage: vi.fn(),
  loadRegistry: vi.fn(),
  installSkillPackage: vi.fn(),
  toastSuccess: vi.fn(),
  overrides: new Map<string, boolean>(),
}));

vi.mock('../ConfigContext', () => ({ useConfig: () => ({ config: {}, upsert: mocks.upsert }) }));
vi.mock('../settings/capabilities/CapabilitiesSection', () => ({ CapabilityDefault: () => null }));

vi.mock('../../api', () => ({
  skillCatalogHandler: (...a: unknown[]) => mocks.skillCatalogHandler(...a),
  refreshSkillCatalog: (...a: unknown[]) => mocks.refreshSkillCatalog(...a),
  setSessionSkills: (...a: unknown[]) => mocks.setSessionSkills(...a),
  installSkillPackage: (...a: unknown[]) => mocks.installSkillPackage(...a),
  removeSkillPackage: (...a: unknown[]) => mocks.removeSkillPackage(...a),
}));

vi.mock('../../store/skillOverrides', () => ({
  loadSkillOverrides: vi.fn(async () => true),
  saveSkillOverrides: vi.fn(async () => undefined),
  setSkillOverride: (name: string, enabled: boolean) => mocks.overrides.set(name, enabled),
  isSkillEnabled: (name: string) => mocks.overrides.get(name) ?? true,
  getSkillOverrides: () => mocks.overrides,
}));

vi.mock('../../toasts', () => ({
  toastSuccess: mocks.toastSuccess,
  toastError: vi.fn(),
  toastInfo: vi.fn(),
}));

// The one fetch on the path. Everything between the catalog and the badge —
// SkillsView's installed-name set and BrowseSkillsModal's `isInstalled` — is
// the real code.
vi.mock('../baam/registry', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../baam/registry')>()),
  loadRegistry: mocks.loadRegistry,
}));

vi.mock('../Layout/MainPanelLayout', () => ({
  MainPanelLayout: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../Layout/ReadableContent', () => ({
  ReadableContent: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../ui/scroll-area', () => ({
  ScrollArea: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('./AddSkillModal', () => ({ default: () => null }));
vi.mock('./CustomSkillModal', () => ({ default: () => null }));

const state = {
  machineEnabled: true,
  session: 'default' as const,
  sessionViaBundle: false,
  hiddenContext: false,
  effective: true,
};

/** A bundle exactly as the catalog reports one installed from the marketplace. */
function installedBundle(directoryName: string, members: string[]): CatalogBundle {
  return {
    name: directoryName,
    // The importer writes the id into `displayName` too when the archive
    // declares no name, which is what Settings renders.
    displayName: directoryName,
    directory: `/skills/${directoryName}`,
    sourceRoot: '/skills',
    source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
    skills: members,
    package: null,
    builtin: false,
    state,
  };
}

function installedSkill(name: string): CatalogSkill {
  return {
    name,
    description: `${name} does things`,
    slug: name,
    directory: `/skills/${name}`,
    sourceRoot: '/skills',
    source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
    bundle: null,
    builtin: false,
    state,
  };
}

const registryEntry = (id: string, name: string, type: string) => ({
  id,
  name,
  category: 'Biomedical' as const,
  type,
  description: `${name} description`,
  tags: [],
  keywords: [],
  download: `https://example.com/${id}.zip`,
  filename: `${id}.zip`,
});

const SINGLE_CELL = registryEntry('single-cell', 'Single-cell', '14 skills · auto-applied');
const SCIENTIFIC = registryEntry(
  'scientific-research',
  'Scientific Research',
  'User-invocable · /scientific-research'
);

function serve(view: Partial<CatalogView>) {
  const full: CatalogView = { generation: 1, roots: [], skills: [], bundles: [], ...view };
  mocks.skillCatalogHandler.mockResolvedValue({ data: full });
  mocks.refreshSkillCatalog.mockResolvedValue({ data: full });
}

/** The row the modal renders for one registry entry. */
function row(name: string) {
  const row = screen
    .getAllByText(name)
    .map((node) => node.closest<HTMLElement>('[data-marketplace-row]'))
    .find((node): node is HTMLElement => node !== null);
  if (!row) throw new Error(`no Browse skills row for ${name}`);
  return row;
}

/** Wait for the personal section to list `count` entries. */
async function biorouterGroup(count: number) {
  await waitFor(() => expect(document.querySelectorAll('[data-skill-row]')).toHaveLength(count));
}

/** Open Browse skills the way a person does: the band's Add menu, then Install multiple skills. */
async function chooseBrowse() {
  await userEvent.click(screen.getByRole('button', { name: SKILLS_COPY.add }));
  await userEvent.click(await screen.findByRole('menuitem', { name: SKILLS_COPY.bulk }));
  await screen.findByRole('dialog', { name: BROWSE_SKILLS_COPY.title });
  await waitFor(() => expect(row('Single-cell')).toHaveTextContent(SINGLE_CELL.description));
}

async function openBrowse() {
  render(<SkillsView />);
  await biorouterGroup(2);
  await chooseBrowse();
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.overrides.clear();
  // @ts-expect-error test shim
  window.electron = { openDirectoryInExplorer: vi.fn(), readFile: vi.fn() };
  mocks.loadRegistry.mockResolvedValue({
    registry: { version: 1, extensions: [], skills: [SINGLE_CELL, SCIENTIFIC] },
    live: true,
    fetchedAt: '2026-09-13T00:00:00Z',
  });
});

describe('Skills marketplace', () => {
  it('opens a listing on who made it, its version, license and skills, and its row on none of them', async () => {
    const credits = readCreditsDocument(bundledCredits)!;
    // One listing from each BAAM category, a bundle among them.
    const ofCategory = new Map(FALLBACK_REGISTRY.skills.map((entry) => [entry.category, entry]));
    const single = FALLBACK_REGISTRY.skills.find((entry) => entry.id === 'single-cell')!;
    const skills = [...new Set([single, ...ofCategory.values()])];
    mocks.loadRegistry.mockResolvedValue({
      registry: { ...FALLBACK_REGISTRY, extensions: [], skills },
      live: true,
    });
    serve({ skills: [] });
    render(<SkillsView />);
    fireEvent.click(await screen.findByRole('button', { name: /^Show all 4/ }));
    for (const entry of skills) {
      const opener = (await screen.findAllByRole('button', { name: entry.name }))[0];
      const { line } = registryCredit(credits, 'skills', entry.id)!;
      const { members, version } = marketplaceDetails(entry)!;
      const text = opener.closest('[data-library-id]')!.textContent!;
      expect(text, entry.id).toBe(entry.name + entry.description);

      fireEvent.click(opener);
      const card = await screen.findByRole('dialog', { name: entry.name });
      expect(fact(card, CARD_COPY.madeBy), entry.id).toBe(madeBy(line));
      expect(fact(card, CARD_COPY.curatedBy), entry.id).toBe(CURATOR);
      expect(fact(card, CARD_COPY.version)).toBe(
        CARD_COPY.version + ' ' + SKILLS_COPY.marketVersion(version)
      );
      if (entry.license) expect(fact(card, CARD_COPY.license)).toContain(entry.license);
      const heading = within(card).queryByRole('heading', { name: SKILLS_COPY.marketMembers });
      expect(Boolean(heading), entry.id).toBe(members.length > 0);
      if (members.length > 6)
        expect(within(card).getByRole('button', { name: 'Show all ' + members.length }));
      fireEvent.click(within(card).getByRole('button', { name: 'Close' }));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    }
  });

  it("gives an installed copy its listing's source, license and tags in its card", async () => {
    const entry = FALLBACK_REGISTRY.skills.find((skill) => skill.id === 'scientific-research')!;
    mocks.loadRegistry.mockResolvedValue({
      registry: { ...FALLBACK_REGISTRY, extensions: [], skills: [entry] },
      live: true,
    });
    const baam = { registryId: entry.id, state: 'upToDate', version: '1.2.0', updates: 'auto' };
    serve({ skills: [{ ...installedSkill(entry.id), baam } as CatalogSkill] });
    render(<SkillsView />);
    fireEvent.click(await screen.findByRole('button', { name: entry.id }));
    const card = await screen.findByRole('dialog', { name: entry.id });
    await waitFor(() => expect(fact(card, CARD_COPY.source)).not.toBeNull());
    expect(fact(card, CARD_COPY.source)).toBe(CARD_COPY.source + ' BaranziniLab/biorouter-skills');
    expect(fact(card, CARD_COPY.license)).toBe(CARD_COPY.license + ' ' + entry.license);
    expect(fact(card, CARD_COPY.tags)).toBe(CARD_COPY.tags + ' ' + entry.tags.join(', '));
    expect(fact(card, CARD_COPY.version)).toMatch('1.2.0');
  });

  it('installs by registry id and reports a replacement from the daemon', async () => {
    serve({ skills: [] });
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'installed',
        installed: [
          {
            displayName: 'Scientific Research',
            kind: 'single',
            skills: ['scientific-research'],
            replaced: true,
          },
        ],
      },
    });
    mocks.refreshSkillCatalog.mockResolvedValue({
      data: {
        generation: 2,
        roots: [],
        skills: [installedSkill('scientific-research')],
        bundles: [],
      },
    });
    render(<SkillsView />);
    const button = await screen.findByRole('button', { name: 'Install Scientific Research' });
    await waitFor(() => expect(button).toBeEnabled());
    await userEvent.click(button);
    await waitFor(() =>
      expect(mocks.installSkillPackage).toHaveBeenCalledWith({
        body: { registryId: 'scientific-research' },
        throwOnError: true,
      })
    );
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: 'Install Scientific Research' })).toBeNull()
    );
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      expect.objectContaining({ title: '1 skill reinstalled' })
    );
  });

  it('distinguishes a local name collision from an install with a BAAM receipt', async () => {
    serve({ skills: [installedSkill('scientific-research')] });
    render(<SkillsView />);
    await biorouterGroup(1);
    await userEvent.click(await screen.findByRole('button', { name: 'Scientific Research' }));
    const card = await screen.findByRole('dialog');
    expect(card).toHaveTextContent('Its source may differ');
    expect(within(card).queryByRole('button', { name: 'Install' })).toBeNull();
    await userEvent.click(
      within(card).getByRole('button', { name: 'Show scientific-research in Yours' })
    );
    expect(await screen.findByRole('switch', { name: 'scientific-research' })).toBeInTheDocument();
    expect(mocks.installSkillPackage).not.toHaveBeenCalled();
  });

  it('waits for an explicit choice and binds it to the returned plan', async () => {
    serve({ skills: [] });
    mocks.installSkillPackage
      .mockResolvedValueOnce({
        data: {
          status: 'needsChoice',
          planId: 'plan-23',
          preview: {
            ambiguity: { reason: 'Choose an installation.' },
            components: [{ name: 'one' }, { name: 'two' }],
          },
        },
      })
      .mockResolvedValueOnce({
        data: {
          status: 'installed',
          installed: [
            { displayName: 'Single-cell', kind: 'bundle', skills: ['one', 'two'], replaced: false },
          ],
        },
      });
    render(<SkillsView />);
    const button = await screen.findByRole('button', { name: 'Install Single-cell' });
    await waitFor(() => expect(button).toBeEnabled());
    await userEvent.click(button);
    const card = await screen.findByRole('dialog');
    expect(card).toHaveTextContent('Choose an installation.');
    expect(mocks.installSkillPackage).toHaveBeenCalledTimes(1);
    await userEvent.click(within(card).getByRole('button', { name: 'Install as one bundle' }));
    await waitFor(() =>
      expect(mocks.installSkillPackage).toHaveBeenLastCalledWith({
        body: { planId: 'plan-23', choice: 'bundle' },
        throwOnError: true,
      })
    );
  });
});

describe('Browse skills and the installed catalog agree about a bundle', () => {
  /**
   * The blocker, stated as the user meets it: the bundle IS installed — it is
   * the row under "Biorouter 2" one click away — and the modal offered it
   * again because the directory it landed in was `d92c1c985d54-single-cell`.
   */
  it('marks a bundle installed under a staging-nonce directory as installed', async () => {
    serve({
      skills: [installedSkill('scientific-research')],
      bundles: [
        installedBundle('d92c1c985d54-single-cell', ['single-cell-clustering', 'single-cell-io']),
      ],
    });

    await openBrowse();

    const bundleRow = row('Single-cell');
    expect(within(bundleRow).getByText('Installed')).toBeInTheDocument();
    expect(bundleRow.querySelector('input[type=checkbox]')).toBeDisabled();
  });

  /**
   * The half that always worked, kept beside it: a single skill installs under
   * its frontmatter name and has to keep reading installed. Without this, a
   * "fix" that marked every registry row installed would pass the case above.
   */
  it('still marks a single skill installed under its plain id', async () => {
    serve({
      skills: [installedSkill('scientific-research')],
      bundles: [
        installedBundle('d92c1c985d54-single-cell', ['single-cell-clustering', 'single-cell-io']),
      ],
    });

    await openBrowse();

    const singleRow = row('Scientific Research');
    expect(within(singleRow).getByText('Installed')).toBeInTheDocument();
    expect(singleRow.querySelector('input[type=checkbox]')).toBeDisabled();
  });

  /**
   * The false positive the narrow rule exists to refuse. Widen
   * `withoutStagingNonce` to "strip whatever precedes the first dash" — the
   * obvious cheap version — and an unrelated package called
   * `chip-single-cell` starts reporting the marketplace's `single-cell` as
   * installed, and the user can no longer install it at all. Twelve hex digits
   * exactly is what separates the nonce this app wrote from a package name that
   * happens to contain a dash.
   */
  it('does not read an unrelated package name as a de-nonced registry id', async () => {
    serve({
      skills: [],
      bundles: [installedBundle('chip-single-cell', ['chip-member'])],
    });

    render(<SkillsView />);
    await biorouterGroup(1);
    await chooseBrowse();

    const entry = row('Single-cell');
    expect(within(entry).queryByText('Installed')).not.toBeInTheDocument();
    expect(entry.querySelector('input[type=checkbox]')).not.toBeDisabled();
  });

  /**
   * And the negative: nothing on disk resembling a registry id leaves both rows
   * selectable. This is the assertion that would have to fail for the two above
   * to be measuring the badge rather than a component that renders "Installed"
   * unconditionally.
   */
  it('leaves a registry entry selectable when nothing on disk matches it', async () => {
    serve({
      skills: [installedSkill('some-other-skill')],
      bundles: [installedBundle('a1b2c3d4e5f6-unrelated-pack', ['member-one'])],
    });

    render(<SkillsView />);
    await biorouterGroup(2);
    await chooseBrowse();

    for (const name of ['Single-cell', 'Scientific Research']) {
      const entry = row(name);
      expect(within(entry).queryByText('Installed')).not.toBeInTheDocument();
      expect(entry.querySelector('input[type=checkbox]')).not.toBeDisabled();
    }
  });
});

/**
 * The dialog opens from a menu item, which is the one Radix pairing that can strand
 * `pointer-events: none` on `<body>` when the menu's dismissal and the dialog's mount
 * overlap. Closing the dialog must leave the page clickable.
 */
describe('Browse skills opened from the Add menu', () => {
  it('leaves the page clickable after the dialog closes', async () => {
    serve({ skills: [installedSkill('scientific-research')], bundles: [] });
    render(<SkillsView />);
    await biorouterGroup(1);
    await chooseBrowse();

    await userEvent.keyboard('{Escape}');
    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: BROWSE_SKILLS_COPY.title })).toBeNull()
    );
    await waitFor(() => expect(document.body.style.pointerEvents).not.toBe('none'));
    expect(screen.getByRole('button', { name: SKILLS_COPY.add })).toBeInTheDocument();
  });
});
