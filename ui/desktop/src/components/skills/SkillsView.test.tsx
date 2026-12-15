import { showLocal, openCard, rowOf } from './skillsViewTestHelpers';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { isMacPlatform } from '../ui/copy';
import SkillsView from './SkillsView';
import { SKILLS_COPY } from './copy';
import { CREDITS_COPY } from '../baam/copy';
import { CARD_COPY } from '../library/copy';
import { CURATOR, fact, madeBy } from '../library/cardTestHelpers';
import { resetMarketplaceCreditsForTest } from '../baam/credits';
import type { CatalogBundle, CatalogSkill, CatalogView } from '../../api';
import { resetPanelStoreForTests } from '../artifacts/panel/panelStore';
import { writingBundle } from './bundleTestHelpers';
import { itemLabel, menuKeys } from '../../test/menuKeys';

const mocks = vi.hoisted(() => ({
  skillCatalogHandler: vi.fn(),
  upsert: vi.fn(),
  refreshSkillCatalog: vi.fn(),
  setSessionSkills: vi.fn(),
  removeSkillPackage: vi.fn(),
  saveSkillOverrides: vi.fn(async () => undefined),
  loadSkillOverrides: vi.fn(async () => true),
  overrides: new Map<string, boolean>(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock('../ConfigContext', () => ({ useConfig: () => ({ config: {}, upsert: mocks.upsert }) }));
vi.mock('../settings/capabilities/CapabilitiesSection', () => ({ CapabilityDefault: () => null }));

vi.mock('../library/catalog', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../library/catalog')>()),
  useLibraryRegistry: () => ({
    load: { registry: { skills: [], extensions: [] }, live: true },
    loading: false,
    refresh: vi.fn(),
  }),
}));
vi.mock('../../api', () => ({
  skillCatalogHandler: (...a: unknown[]) => mocks.skillCatalogHandler(...a),
  refreshSkillCatalog: (...a: unknown[]) => mocks.refreshSkillCatalog(...a),
  setSessionSkills: (...a: unknown[]) => mocks.setSessionSkills(...a),
  removeSkillPackage: (...a: unknown[]) => mocks.removeSkillPackage(...a),
}));

vi.mock('../../store/skillOverrides', () => ({
  loadSkillOverrides: mocks.loadSkillOverrides,
  saveSkillOverrides: mocks.saveSkillOverrides,
  setSkillOverride: (name: string, enabled: boolean) => mocks.overrides.set(name, enabled),
  isSkillEnabled: (name: string) => mocks.overrides.get(name) ?? true,
  getSkillOverrides: () => mocks.overrides,
}));

vi.mock('../../toasts', () => ({
  toastSuccess: mocks.toastSuccess,
  toastError: mocks.toastError,
  toastInfo: mocks.toastInfo,
}));

vi.mock('../Layout/MainPanelLayout', () => ({
  MainPanelLayout: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock('../Layout/ReadableContent', () => ({
  ReadableContent: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
// Radix's ScrollArea needs a ResizeObserver jsdom does not have, and the view only needs the
// children (the same stand-in the Workflows and Scheduler tests use).
vi.mock('../ui/scroll-area', () => ({
  ScrollArea: ({ children }: { children: React.ReactNode }) => (
    <div data-testid="list-scroller">{children}</div>
  ),
}));
vi.mock('../baam/BrowseSkillsModal', () => ({ default: () => null }));
// The side panel itself has its own suites; here it only has to show which file it was handed.
// The panel stands in for the real viewer: it names the file the page's panel shows in front.
vi.mock('../artifacts/ArtifactViewer', async () => {
  const { usePanel } = await import('../artifacts/panel/usePanel');
  const { activeTabOf, currentEntry } = await import('../artifacts/panel/panelHistory');
  return {
    default: function PanelStandIn({ panelKey }: { panelKey: `view:${string}` }) {
      const place = currentEntry(activeTabOf(usePanel(panelKey)))?.place;
      return <div data-testid="artifact-viewer">{place?.kind === 'file' ? place.path : null}</div>;
    },
  };
});
vi.mock('./AddSkillModal', () => ({ default: () => null }));
vi.mock('./CustomSkillModal', () => ({ default: () => null }));

const state = {
  machineEnabled: true,
  session: 'default' as const,
  sessionViaBundle: false,
  hiddenContext: false,
  effective: true,
};

function skill(name: string, overrides: Partial<CatalogSkill> = {}): CatalogSkill {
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
    ...overrides,
  };
}

function bundle(
  name: string,
  members: string[],
  overrides: Partial<CatalogBundle> = {}
): CatalogBundle {
  return {
    name,
    displayName: name,
    directory: `/skills/${name}`,
    sourceRoot: '/skills',
    source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
    skills: members,
    package: null,
    builtin: false,
    state,
    ...overrides,
  };
}

function serve(view: Partial<CatalogView>) {
  const full: CatalogView = { generation: 1, roots: [], skills: [], bundles: [], ...view };
  mocks.skillCatalogHandler.mockResolvedValue({ data: full });
  mocks.refreshSkillCatalog.mockResolvedValue({ data: full });
}

function rowNames() {
  return [...document.querySelectorAll('[data-skill-row]')].map((row) =>
    row.querySelector('[data-library-open]')?.getAttribute('aria-label')
  );
}

/** Open a row's `⋯` menu and return the names of its items. */
async function openRowMenu(name: string) {
  const user = userEvent.setup();
  const row = await rowOf(name);
  await user.click(within(row).getByRole('button', { name: SKILLS_COPY.moreActionsNamed(name) }));
  await screen.findByRole('menu');
  const items = screen.getAllByRole('menuitem').map(itemLabel);
  return { user, items };
}

/** Choose Delete… from a row's menu. */
async function deleteFromRow(name: string) {
  const { user } = await openRowMenu(name);
  await user.click(screen.getByRole('menuitem', { name: SKILLS_COPY.delete }));
}

/** The band's filter field. */
function filterField() {
  return screen.getByRole('searchbox', { name: SKILLS_COPY.filterLabel });
}

beforeEach(() => {
  vi.clearAllMocks();
  resetPanelStoreForTests();
  mocks.overrides.clear();
  resetMarketplaceCreditsForTest();
  // @ts-expect-error test shim
  window.electron = { openDirectoryInExplorer: vi.fn(), readFile: vi.fn() };
  serve({ skills: [skill('my-skill')] });
});

describe('SkillsView', () => {
  /**
   * The visible half of #113 root cause 2: BiorOffice's bundled skills were
   * loaded by the model and had no row here, because this view scanned three
   * roots against the backend's seven.
   */
  it('lists extension-bundled skills in a group of their own, open from the start', async () => {
    serve({
      skills: [
        skill('my-skill'),
        skill('word', {
          sourceRoot: '/extensions/BiorOffice/skills',
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);
    // No click: what is installed is on the page as it opens.
    const row = await rowOf('word');
    expect(row).toHaveTextContent('BiorOffice · word does things');
    // The one group there is names itself beside Local instead of under it.
    expect(screen.getByText(SKILLS_COPY.groups.extensions)).toBeInTheDocument();
    expect(screen.getByText(/^Personal$/)).toBeInTheDocument();
  });

  /**
   * Principle 10: names, not ids (V3-R3-5). The catalog reports the extension's config key
   * (`cdwagent`); the heading's caps style hid the difference on screen, but a screen reader
   * read the key, and `codegraphagent` would have read as one word instead of the name the
   * marketplace gives it. The one name resolver decides, on each row of the one group they share.
   */
  it('names the extension a skill came with by its display name, not its config key', async () => {
    const supplied = (extension: string) => ({
      sourceRoot: `/extensions/${extension}/skills`,
      source: { kind: 'extension' as const, extension, label: extension },
    });
    serve({
      skills: [
        skill('cohorts', supplied('cdwagent')),
        skill('callers', supplied('codegraphagent')),
        skill('word', supplied('bioroffice')),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('cohorts');
    expect(screen.getAllByText(SKILLS_COPY.groups.extensions)).toHaveLength(1);
    for (const [name, extension] of [
      ['word', 'BiorOffice'],
      ['callers', 'CodeGraph for Biorouter'],
      ['cohorts', 'UCSF Clinical Data Warehouse'],
    ]) {
      // The row's description is what a reader hears after its name.
      expect(
        within(await rowOf(name)).getByRole('button', { name, description: /./ })
      ).toHaveAccessibleDescription(extension + ' · ' + name + ' does things');
    }
    expect(screen.queryByText(/\b(cdwagent|codegraphagent|bioroffice)\b/)).toBeNull();
  });

  /**
   * A skill an extension supplies is not the user's to delete — the extension
   * would put it back. Same lesson as the built-in badge, second case.
   */
  it('offers no Delete for a skill an installed extension supplies', async () => {
    serve({
      skills: [
        skill('word', {
          sourceRoot: '/extensions/BiorOffice/skills',
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);
    await showLocal();
    const { items } = await openRowMenu('word');
    expect(items).toEqual(
      expect.arrayContaining(['Turn off', SKILLS_COPY.openFolder, SKILLS_COPY.copySkillMd])
    );
    expect(items).not.toContain(SKILLS_COPY.delete);
  });

  /** The row has a separate opener and a single menu. */
  it('puts a skill row’s actions in one menu, in a fixed order', async () => {
    render(<SkillsView />);
    const { items } = await openRowMenu('my-skill');
    expect(items[0]).toBe('Turn off');
    expect(items.filter((item) => item !== 'Show details').slice(1)).toEqual([
      SKILLS_COPY.openFolder,
      SKILLS_COPY.copySkillMd,
      SKILLS_COPY.delete,
    ]);
    // One stretched opener for the whole row.
    const row = await rowOf('my-skill');
    expect(row.querySelectorAll('[data-library-open]')).toHaveLength(1);
  });

  it('gives each item of a skill row a letter, and runs the one pressed', async () => {
    render(<SkillsView />);
    const { user } = await openRowMenu('my-skill');
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Turn off', 'T'],
      [SKILLS_COPY.openFolder, 'O'],
      [SKILLS_COPY.copySkillMd, 'C'],
      [SKILLS_COPY.delete, 'Backspace'],
      ['Show details', 'V'],
    ]);
    await user.keyboard('o');
    expect(window.electron.openDirectoryInExplorer).toHaveBeenCalledWith('/skills/my-skill');

    await openRowMenu('my-skill');
    await user.keyboard('{Backspace}');
    expect(await screen.findByRole('dialog')).toHaveTextContent('my-skill');
    expect(mocks.removeSkillPackage).not.toHaveBeenCalled();
  });

  it('has the same letters in the card, less the switch and the details it already is', async () => {
    const user = userEvent.setup();
    render(<SkillsView />);
    const card = await openCard('my-skill');
    await user.click(
      within(card).getByRole('button', { name: SKILLS_COPY.moreActionsNamed('my-skill') })
    );
    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      [SKILLS_COPY.openFolder, 'O'],
      [SKILLS_COPY.copySkillMd, 'C'],
      [SKILLS_COPY.delete, 'Backspace'],
    ]);
    await user.keyboard('o');
    expect(window.electron.openDirectoryInExplorer).toHaveBeenCalledWith('/skills/my-skill');
  });

  it('names each ⋯ button by its row, so a screen reader can tell them apart', async () => {
    serve({ skills: [skill('alpha'), skill('beta')] });
    render(<SkillsView />);
    await screen.findByText('alpha');
    expect(
      screen.getByRole('button', { name: SKILLS_COPY.moreActionsNamed('alpha') })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: SKILLS_COPY.moreActionsNamed('beta') })
    ).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'More actions' })).not.toBeInTheDocument();
  });

  it('opens a skill’s folder from its menu', async () => {
    render(<SkillsView />);
    const { user } = await openRowMenu('my-skill');
    await user.click(screen.getByRole('menuitem', { name: SKILLS_COPY.openFolder }));
    expect(window.electron.openDirectoryInExplorer).toHaveBeenCalledWith('/skills/my-skill');
  });

  it('opens the same menu on right-click', async () => {
    render(<SkillsView />);
    fireEvent.contextMenu(await rowOf('my-skill'));
    expect(
      await screen.findByRole('menuitem', { name: SKILLS_COPY.copySkillMd })
    ).toBeInTheDocument();
  });

  /** The switch is named by the row's title, the same in both states (spec 2.6). */
  it('names each switch by its row, whatever its state', async () => {
    render(<SkillsView />);
    await openCard('my-skill');
    const toggle = await screen.findByRole('switch', { name: 'my-skill' });
    expect(toggle).toHaveAttribute('aria-checked', 'true');
  });

  it('keeps the source folder out of the row', async () => {
    serve({
      skills: [
        skill('word', {
          sourceRoot: '/extensions/BiorOffice/skills',
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);
    await showLocal();
    const row = await rowOf('word');
    expect(row).not.toHaveTextContent('/extensions/BiorOffice/skills');
  });

  it('opens one package card with its components', async () => {
    serve({
      skills: [
        skill('hyperframes', { bundle: 'hyperframes', slug: 'hyperframes/hyperframes' }),
        skill('media-use', { bundle: 'hyperframes', slug: 'hyperframes/media-use' }),
      ],
      bundles: [
        bundle('hyperframes', ['hyperframes', 'media-use'], {
          displayName: 'HyperFrames',
          package: {
            id: 'hyperframes',
            displayName: 'HyperFrames',
            version: '0.8.12',
            entryPoint: 'hyperframes',
            sourceUrl: null,
            sourceRef: null,
            resolvedCommit: null,
            installer: null,
            installedAt: null,
            groups: { core: ['hyperframes'], 'on-demand': ['media-use'] },
          },
        }),
      ],
    });
    render(<SkillsView />);

    expect(await screen.findByText('HyperFrames')).toBeInTheDocument();
    expect(screen.getByText(/^Personal$/)).toBeInTheDocument();

    // The row is the name and one line: no version, no entry point, no members.
    expect(screen.getByText(SKILLS_COPY.bundleSummary(2))).toBeInTheDocument();
    expect(await rowOf('HyperFrames')).not.toHaveTextContent('0.8.12');
    expect(screen.queryByText(SKILLS_COPY.entryPoint)).not.toBeInTheDocument();
    expect(screen.queryByText('media-use')).not.toBeInTheDocument();

    const card = await openCard('HyperFrames');
    expect(fact(card, SKILLS_COPY.entryPoint)).toBe(SKILLS_COPY.entryPoint + ' hyperframes');
    expect(fact(card, CARD_COPY.version)).toBe(CARD_COPY.version + ' 0.8.12');
    const list = await within(screen.getByRole('dialog')).findByRole('list');
    const items = within(list).getAllByRole('listitem');
    expect(items).toHaveLength(2);
    expect(items[1]).toHaveTextContent('media-use');
    expect(items[1]).toHaveTextContent('· on-demand');
    expect(screen.getByRole('dialog')).toHaveTextContent('HyperFrames');
  });

  /// Skill names are PROSE and must be set in the body font.
  ///
  /// The collapsed member list was once `font-mono` while "entry point: …"
  /// three lines above it, printing one of those very same names, was body:
  /// one string, two typefaces, in one card. Members now appear only when the
  /// row is open, and they stay in the body font there.
  ///
  /// jsdom never runs Tailwind, so a computed-style assertion would pass
  /// whatever the class says. This asserts the CLASS, and walks the ancestors
  /// because `font-mono` on a parent is inherited — which is how this would
  /// regress without the element itself being touched.
  it('sets package member names in the body font, not monospace', async () => {
    serve({
      skills: [
        skill('hyperframes', { bundle: 'hyperframes', slug: 'hyperframes/hyperframes' }),
        skill('media-use', { bundle: 'hyperframes', slug: 'hyperframes/media-use' }),
      ],
      bundles: [
        bundle('hyperframes', ['hyperframes', 'media-use'], {
          displayName: 'HyperFrames',
          package: {
            id: 'hyperframes',
            displayName: 'HyperFrames',
            version: '0.8.12',
            entryPoint: 'hyperframes',
            sourceUrl: null,
            sourceRef: null,
            resolvedCommit: null,
            installer: null,
            installedAt: null,
            groups: { core: ['hyperframes'], 'on-demand': ['media-use'] },
          },
        }),
      ],
    });
    render(<SkillsView />);

    await openCard('HyperFrames');
    const members = within(screen.getByRole('dialog')).getByText('media-use');
    // The same name, in the same row, is body font here too.
    expect(screen.getByText('hyperframes', { selector: 'dd' }).className).not.toMatch(/font-mono/);

    expect(members.className).not.toMatch(/font-mono/);
    for (let node = members.parentElement; node; node = node.parentElement) {
      expect(node.className ?? '').not.toMatch(/font-mono/);
      if (node.tagName === 'BODY') break;
    }
  });

  it('keeps same-named package members scoped to their physical root', async () => {
    const projectRoot = '/project/.biorouter/skills';
    serve({
      skills: [
        skill('alpha', { bundle: 'pack', slug: 'pack/alpha' }),
        skill('beta', {
          bundle: 'pack',
          slug: 'pack/beta',
          directory: `${projectRoot}/pack/beta`,
          sourceRoot: projectRoot,
          source: { kind: 'project', extension: null, label: 'Project' },
        }),
      ],
      bundles: [
        bundle('pack', ['alpha'], { displayName: 'Installed Pack' }),
        bundle('pack', ['beta'], {
          displayName: 'Project Pack',
          directory: `${projectRoot}/pack`,
          sourceRoot: projectRoot,
          source: { kind: 'project', extension: null, label: 'Project' },
        }),
      ],
    });
    render(<SkillsView />);

    const installed = await openCard('Installed Pack');
    expect(within(installed as HTMLElement).getByRole('list')).toHaveTextContent('alpha');
    expect(within(installed as HTMLElement).getByRole('list')).not.toHaveTextContent('beta');

    await userEvent.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    const project = await openCard('Project Pack');
    expect(within(project as HTMLElement).getByRole('list')).toHaveTextContent('beta');
    expect(within(project as HTMLElement).getByRole('list')).not.toHaveTextContent('alpha');
  });

  it('removes a package through the importer rather than deleting a directory', async () => {
    serve({
      skills: [skill('alpha', { bundle: 'pack', slug: 'pack/alpha' })],
      bundles: [bundle('pack', ['alpha'])],
    });
    mocks.removeSkillPackage.mockResolvedValue({ data: { id: 'pack' } });
    render(<SkillsView />);

    await deleteFromRow('pack');
    fireEvent.click(await screen.findByRole('button', { name: SKILLS_COPY.confirmDeletePackage }));

    await waitFor(() => expect(mocks.removeSkillPackage).toHaveBeenCalledTimes(1));
    expect(mocks.removeSkillPackage.mock.calls[0][0].body).toEqual({
      id: 'pack',
      sourceRoot: '/skills',
    });
  });

  /**
   * A skill's directory name and its declared name are allowed to differ, and
   * the frontmatter is what wins for identity — so removal must use the
   * INSTALLED directory or it would miss the folder entirely.
   */
  it('removes a single skill by its installed directory, not its declared name', async () => {
    serve({
      skills: [skill('gwas-pipeline', { slug: 'run-gwas', directory: '/skills/run-gwas' })],
    });
    mocks.removeSkillPackage.mockResolvedValue({ data: { id: 'run-gwas' } });
    render(<SkillsView />);

    await deleteFromRow('gwas-pipeline');
    fireEvent.click(await screen.findByRole('button', { name: SKILLS_COPY.confirmDelete }));

    await waitFor(() => expect(mocks.removeSkillPackage).toHaveBeenCalledTimes(1));
    expect(mocks.removeSkillPackage.mock.calls[0][0].body.id).toBe('run-gwas');
  });

  it('reports a catalog it could not read instead of claiming there are no skills', async () => {
    mocks.skillCatalogHandler.mockRejectedValue(new Error('daemon is down'));
    mocks.refreshSkillCatalog.mockRejectedValue(new Error('daemon is down'));
    render(<SkillsView />);
    expect(await screen.findByText(/Could not read the skill catalog/)).toBeInTheDocument();
    // The failure is the only thing said. An empty state beside it would be the
    // "there are no skills" claim this test is named for, in a second voice.
    expect(screen.queryByText(/Nothing here yet|of your own yet/)).not.toBeInTheDocument();
  });

  /** The page title is the shared header's `<h1>`, not a heading of this view's own. */
  it('titles the page once, at level 1', async () => {
    render(<SkillsView />);
    await screen.findByText('my-skill');
    expect(screen.getByRole('heading', { level: 1, name: 'Skills' })).toBeInTheDocument();
  });

  /**
   * The band is the window's drag region on this route, so it must not scroll
   * away with a long list: it sits outside the scroller, which holds the rows.
   */
  it('keeps the band outside the scroller, so a long list never scrolls it away', async () => {
    render(<SkillsView />);
    const scroller = document.querySelector('[data-library-scroll]');
    const band = screen.getByTestId('page-header');
    expect(scroller).not.toContainElement(band);
    expect(scroller).toContainElement(await screen.findByText('my-skill'));
  });

  it('focuses the filter on the find shortcut', async () => {
    render(<SkillsView />);
    await screen.findByText('my-skill');
    const mac = isMacPlatform();
    fireEvent.keyDown(window, { key: 'f', metaKey: mac, ctrlKey: !mac });
    expect(filterField()).toHaveFocus();
  });

  /**
   * The band (spec 3.11): the explanation is help on demand, the filter is
   * visible, and the three ways in are one Add menu rather than three buttons.
   */
  it('puts the help, the filter and one Add menu in the band', async () => {
    const user = userEvent.setup();
    render(<SkillsView />);
    await screen.findByText('my-skill');

    expect(screen.queryByText(SKILLS_COPY.info, { selector: 'p' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'About Skills' })).toHaveAccessibleDescription(
      SKILLS_COPY.info
    );
    expect(filterField()).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Browse skills|Add custom skill/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: SKILLS_COPY.add }));
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      [SKILLS_COPY.browse, 'B'],
      [SKILLS_COPY.fromSource, 'F'],
      [SKILLS_COPY.write, 'N'],
      [SKILLS_COPY.bulk, 'S'],
    ]);
  });
});

/**
 * The empty, loading and search-empty branches, which were one `<p>` holding
 * four different sentences.
 *
 * ⚠ The skeletons are keyed on an EMPTY list, not on `loading` alone, and the
 * last test here is what pins that. `reload` raises `loading` after every
 * install, delete and `catalog:changed` rescan as well as on first load — so a
 * branch that asked only whether a load was in flight would replace the whole
 * list with placeholders every time a package was removed. That is the defect
 * `SchedulesView` shipped and had to be rescued from; it is cheaper to assert it
 * here than to rediscover it.
 */
describe('SkillsView empty and loading states', () => {
  const skeletons = () => document.querySelectorAll('[data-slot="skeleton"]');

  it('offers a way to a first skill of your own, in the menu that adds one', async () => {
    serve({});
    render(<SkillsView />);

    // The skills built into Biorouter are there, so nothing on the page may read as empty.
    expect(await screen.findByRole('heading', { name: /^Local/ })).toBeInTheDocument();
    expect(screen.queryByText(/ yet\b/)).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Add skill/ }));
    expect(await screen.findByRole('menuitem', { name: /Write a skill/i })).toBeInTheDocument();
  });

  it('says a search matched nothing without claiming the catalog is empty', async () => {
    serve({ skills: [skill('alpha')] });
    render(<SkillsView />);
    await screen.findByText('alpha');

    fireEvent.change(filterField(), { target: { value: 'zzz' } });

    expect(await screen.findByText(/Nothing matches “zzz”/)).toBeInTheDocument();
    expect(screen.queryByText(/Nothing here yet|of your own yet/)).not.toBeInTheDocument();
  });

  it('shows rows in the shape of rows while the catalog first loads', async () => {
    mocks.skillCatalogHandler.mockReturnValue(new Promise(() => {}));
    render(<SkillsView />);

    await waitFor(() => expect(skeletons().length).toBeGreaterThan(0));
    expect(screen.queryByText(/Nothing here yet|of your own yet/)).not.toBeInTheDocument();
  });

  it('keeps the rows on screen while a rescan is in flight', async () => {
    serve({ skills: [skill('alpha')] });
    mocks.removeSkillPackage.mockResolvedValue({ data: { id: 'alpha' } });
    // A rescan that never settles, which is what a delete leaves in flight.
    mocks.refreshSkillCatalog.mockReturnValue(new Promise(() => {}));
    render(<SkillsView />);

    await deleteFromRow('alpha');
    fireEvent.click(await screen.findByRole('button', { name: SKILLS_COPY.confirmDelete }));

    await waitFor(() => expect(mocks.removeSkillPackage).toHaveBeenCalledTimes(1));
    expect(screen.getByText('alpha')).toBeInTheDocument();
    expect(skeletons()).toHaveLength(0);
  });
});

/**
 * Library grids separate rows with space and hover. Legacy list hairlines must
 * stay off both real rows and their loading placeholders.
 */
describe('SkillsView rows: fills before lines', () => {
  it('opts every group’s rows out of the row hairline', async () => {
    serve({
      skills: [
        skill('alpha'),
        skill('word', {
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('alpha');

    await showLocal();
    expect(await rowOf('word')).toBeInTheDocument();
    expect(document.querySelectorAll('[data-skill-row]')).toHaveLength(2);
    expect(document.querySelector('[data-skill-row].biorouter-list-row')).toBeNull();
  });

  it('opts the loading rows out too, so they do not show a line the loaded list will not', async () => {
    mocks.skillCatalogHandler.mockReturnValue(new Promise(() => {}));
    render(<SkillsView />);

    await waitFor(() => expect(document.querySelector('[data-slot="skeleton"]')).not.toBeNull());
    expect(
      document.querySelector('[data-slot="skeleton"]')!.closest('.biorouter-list-row')
    ).toBeNull();
  });
});

/**
 * ⚠ **A seeded BUNDLE must offer no Delete, and its own field is the only
 * thing that can say so.** `SkillItem` gates its Trash on `CatalogSkill.builtin`
 * — the daemon's answer, not a list in the renderer — but a bundle row is a
 * different control over a different directory, and it had no such gate. So a
 * shipped bundle rendered a working Trash: `removeSkillPackage` succeeded, the
 * toast confirmed it, and the next startup rewrote the folder. That is exactly
 * regression 1 of #77, one level up from where it was fixed.
 *
 * `CatalogBundle.builtin` is `is_shipped_entry_name` on the Rust side, so this
 * cannot drift from the seeder.
 */
describe('SkillsView built-in bundles', () => {
  it('offers no Delete on a bundle the daemon says it shipped', async () => {
    serve({
      skills: [skill('member', { bundle: 'shipped-bundle', builtin: true })],
      bundles: [bundle('shipped-bundle', ['member'], { builtin: true })],
    });
    render(<SkillsView />);

    await showLocal();
    expect(await rowOf('shipped-bundle')).toBeVisible();
    const { items } = await openRowMenu('shipped-bundle');
    expect(items).not.toContain(SKILLS_COPY.delete);
  });

  /**
   * The control is present for an installed package, so the assertion above is
   * about built-in-ness and not about bundle rows in general.
   */
  it('routes the Knowledge bundle through one Context config toggle, never machine overrides', async () => {
    serve({
      bundles: [bundle('knowledge-bases', ['update-soul'], { builtin: true })],
      skills: [skill('update-soul', { builtin: true, bundle: 'knowledge-bases' })],
    });
    render(<SkillsView />);
    await showLocal();
    const card = await openCard('Knowledge');
    fireEvent.click(within(card).getByRole('switch', { name: 'Knowledge' }));
    await waitFor(() =>
      expect(mocks.upsert).toHaveBeenCalledWith('context_knowledge_bases', false, false)
    );
    expect(mocks.saveSkillOverrides).not.toHaveBeenCalled();
  });

  it('still offers Delete on an installed package', async () => {
    serve({
      skills: [skill('media-use', { bundle: 'hyperframes' })],
      bundles: [bundle('hyperframes', ['media-use'])],
    });
    render(<SkillsView />);

    const { items } = await openRowMenu('hyperframes');
    expect(items).toContain(SKILLS_COPY.delete);
    expect(new Map(menuKeys(screen.getByRole('menu'))).get(SKILLS_COPY.delete)).toBe('Backspace');
  });
});

/**
 * QA finding F5, this view's copy of it.
 *
 * The filter asked whether the WHOLE lowercased query occurred inside one
 * field, so a phrase naming two installed skills matched neither of them, and
 * a one-letter query matched every skill whose prose contained that letter.
 * Both are measured below on the rows the daemon serves; the matcher they now
 * go through is shared with the other library pages.
 */
describe('SkillsView search', () => {
  const search = (term: string) => fireEvent.change(filterField(), { target: { value: term } });

  it('requires every query word and ranks a name match above a description match', async () => {
    serve({
      skills: [
        skill('ggplot', { description: 'R scripting visualization' }),
        skill('pdf'),
        skill('r-scripting', { description: 'ggplot visualization' }),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('ggplot');
    search('R scripting ggplot visualization');
    await waitFor(() => expect(document.querySelectorAll('[data-skill-row]')).toHaveLength(2));
    const rows = document.querySelectorAll('[data-skill-row]');
    expect(rows[0]).toHaveTextContent('r-scripting');
    expect(rows[1]).toHaveTextContent('ggplot');
    expect(screen.queryByText('pdf')).toBeNull();
  });

  /**
   * V3-23. The filter is typed into, so the word under the cursor is read as the
   * START of a name: `gg` on the way to `ggplot` used to list nothing and look
   * broken, while `ggp` found it. See `searchCatalog.ts`, decision 3.
   */
  it('finds a skill from the first letters of its name', async () => {
    serve({ skills: [skill('bb-cli'), skill('ggplot'), skill('pdf')] });
    render(<SkillsView />);
    await screen.findByText('ggplot');

    search('gg');

    expect(await rowOf('ggplot')).toBeInTheDocument();
    expect(screen.queryByText(/Nothing matches/)).not.toBeInTheDocument();
    expect(screen.queryByText('bb-cli')).not.toBeInTheDocument();
    expect(screen.queryByText('pdf')).not.toBeInTheDocument();
  });

  it('reads a one-letter query as the start of a name, not the middle of a word', async () => {
    serve({
      skills: [
        skill('markdown-render'),
        skill('r-scripting'),
        // A word start in the description counts. The middle of a name does not.
        skill('carbon'),
        skill('pdf', { description: 'Read documents' }),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('r-scripting');

    search('R');

    await waitFor(() => expect(rowNames().slice(0, 2)).toEqual(['r-scripting', 'markdown-render']));
    expect(rowNames()).toContain('pdf');
    expect(rowNames()).not.toContain('carbon');
  });

  /**
   * The defect this view had until the floor became per-surface: `SearchBar`
   * refused anything under two characters and reported an EMPTY term, which
   * this view reads as "browsing". Measured in the running app before the fix,
   * on a two-skill catalog: `z` showed both rows under `FROM THIS PROJECT (2)`
   * while `zz` correctly showed "No matching skills" — a control that looks
   * like it filtered and did not.
   */
  it('answers a one-letter query that matches nothing, instead of showing everything', async () => {
    serve({ skills: [skill('markdown-render'), skill('r-scripting')] });
    render(<SkillsView />);
    await screen.findByText('r-scripting');

    search('z');

    expect(await screen.findByText(/Nothing matches “z”/)).toBeInTheDocument();
    expect(screen.queryByText('r-scripting')).not.toBeInTheDocument();
    expect(
      screen.queryByRole('heading', {
        level: 2,
        name: new RegExp(`^${SKILLS_COPY.groups.biorouter}`),
      })
    ).not.toBeInTheDocument();
  });

  it('keeps the provenance groups when nothing is typed', async () => {
    serve({
      skills: [
        skill('my-skill'),
        skill('word', {
          sourceRoot: '/extensions/BiorOffice/skills',
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);

    await showLocal();
    await screen.findByText('word');
    expect(screen.getByText(/^Personal$/)).toBeInTheDocument();
    expect(screen.getByText(SKILLS_COPY.groups.extensions)).toBeInTheDocument();
    expect(
      screen.queryByRole('heading', {
        level: 2,
        name: new RegExp(`^${SKILLS_COPY.groups.matches}`),
      })
    ).not.toBeInTheDocument();
  });

  /**
   * The Delete a row offers follows the ROW's own source, not the heading it
   * happens to sit under — which is the thing one flat ranked list could
   * quietly lose, since `fromExtension` used to be a property of the group.
   */
  it('still offers no Delete for an extension-supplied skill inside the matches list', async () => {
    serve({
      skills: [
        skill('r-scripting'),
        skill('r-plotting', {
          sourceRoot: '/extensions/BiorOffice/skills',
          source: { kind: 'extension', extension: 'BiorOffice', label: 'BiorOffice' },
        }),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('r-scripting');

    search('R');

    expect(await rowOf('r-plotting')).toBeInTheDocument();
    expect((await openRowMenu('r-scripting')).items).toContain(SKILLS_COPY.delete);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument());
    expect((await openRowMenu('r-plotting')).items).not.toContain(SKILLS_COPY.delete);
  });
});

/**
 * J-P06: a machine-wide choice saved under a merged skill's old name now
 * decides its replacement, and Settings says so in one line.
 */
describe('SkillsView superseded names', () => {
  it('says in one line when a saved choice under an old name was carried', async () => {
    serve({
      skills: [
        skill('frontend-design'),
        skill('taste-skill', {
          supersededBy: 'frontend-design',
          replacement: 'frontend-design',
          carried: ['machineDisabled'],
        }),
      ],
    });
    render(<SkillsView />);
    expect(await screen.findByTestId('skills-moved-notice')).toHaveTextContent(
      SKILLS_COPY.movedChoices([['taste-skill', 'frontend-design']])
    );
  });

  it('shows no notice when no choice was carried', async () => {
    serve({
      skills: [
        skill('frontend-design'),
        skill('taste-skill', { supersededBy: 'frontend-design', replacement: 'frontend-design' }),
      ],
    });
    render(<SkillsView />);
    await screen.findByText('frontend-design');
    expect(screen.queryByTestId('skills-moved-notice')).toBeNull();
  });
});

/**
 * J-P06: `ggplot-visualization` replaced a component of `data-visualization`, which is switched
 * off machine-wide, so the replacement stays off and its own switch cannot turn it on. Settings
 * says why in one line naming the bundle, and a switch that could not turn it on says so once,
 * not in red, instead of flipping back with no word.
 */
describe('SkillsView a skill an old bundle keeps off', () => {
  const off = { ...state, machineEnabled: false, effective: false };
  const kept = () => ({
    skills: [
      skill('ggplot-visualization', { state: off, keptOffBy: ['data-visualization'] }),
      skill('data-visualization-ggplot2-fundamentals', {
        bundle: 'data-visualization',
        state: off,
        supersededBy: 'ggplot-visualization',
        replacement: 'ggplot-visualization',
        carried: ['machineBundleDisabled' as const],
      }),
    ],
    bundles: [
      bundle('data-visualization', ['data-visualization-ggplot2-fundamentals'], {
        displayName: 'Data visualization',
        state: off,
      }),
    ],
  });
  const line = 'ggplot-visualization stays off while the Data visualization bundle is off.';

  it('names the bundle that keeps it off, with the way out in an InfoTip', async () => {
    serve(kept());
    render(<SkillsView />);
    const note = await screen.findByTestId('skills-kept-off-notice');
    expect(note).toHaveTextContent(line);
    expect(
      within(note).getByRole('button', { name: `About ${SKILLS_COPY.keptOffTipLabel}` })
    ).toBeInTheDocument();
    expect(note).toHaveTextContent(SKILLS_COPY.keptOffTip);
  });

  it('says why when its switch could not turn it on, and not as an error', async () => {
    serve(kept());
    render(<SkillsView />);
    await openCard('ggplot-visualization');
    fireEvent.click(await screen.findByRole('switch', { name: 'ggplot-visualization' }));

    await waitFor(() => expect(mocks.toastInfo).toHaveBeenCalledTimes(1));
    expect(mocks.toastInfo).toHaveBeenCalledWith({
      title: SKILLS_COPY.keptOffTitle,
      msg: line,
    });
    expect(mocks.toastError).not.toHaveBeenCalled();
    expect(mocks.overrides.get('ggplot-visualization')).toBe(true);
  });

  it('says nothing once the bundle no longer keeps it off', async () => {
    serve({ skills: [skill('ggplot-visualization', { state: off })] });
    render(<SkillsView />);
    await openCard('ggplot-visualization');
    fireEvent.click(await screen.findByRole('switch', { name: 'ggplot-visualization' }));
    await waitFor(() => expect(mocks.saveSkillOverrides).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(mocks.skillCatalogHandler).toHaveBeenCalledTimes(2));
    expect(mocks.toastInfo).not.toHaveBeenCalled();
    expect(screen.queryByTestId('skills-kept-off-notice')).toBeNull();
  });
});

describe('SkillsView, where each item came from (provenance plan, step 3)', () => {
  const FROM = 'From bioSkills by GPTomics (MIT), packaged for Biorouter by the Baranzini Lab.';
  const CURATED = 'Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.';

  /** The card, as it opens, where a skill says who made it. A row carries no mark for it. */
  async function cardOf(name: string) {
    const row = await rowOf(name);
    expect(within(row).queryByRole('button', { name: /^About / })).toBeNull();
    expect(row).not.toHaveTextContent(/Curated|Adapted|Made by|packaged for/);
    const card = await openCard(name);
    expect(within(card).queryByRole('button', { name: 'Details' })).toBeNull();
    return card;
  }
  async function close(dialog: HTMLElement) {
    fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  }

  it("shows a package's credit in its card, with its record one link away", async () => {
    serve({
      skills: [
        skill('single-cell-clustering', { bundle: 'single-cell', slug: 'single-cell/clustering' }),
      ],
      bundles: [
        bundle('single-cell', ['single-cell-clustering'], {
          credit: FROM,
          curatedBy: CURATED,
          origin: 'third-party',
          creditsFile: '/skills/single-cell/PROVENANCE.md',
        }),
      ],
    });
    render(<SkillsView />);
    const card = await cardOf('single-cell');
    expect(fact(card, CARD_COPY.madeBy)).toBe(madeBy(FROM));
    expect(fact(card, CARD_COPY.curatedBy)).toBe(CURATOR);

    fireEvent.click(within(card).getByRole('button', { name: CREDITS_COPY.showProvenance }));
    expect(await screen.findByTestId('artifact-viewer')).toHaveTextContent(
      '/skills/single-cell/PROVENANCE.md'
    );
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    // The record has one door, beside the credit it belongs to.
    await openRowMenu('single-cell');
    expect(screen.queryByRole('menuitem', { name: CREDITS_COPY.showProvenance })).toBeNull();
  });

  it("shows a skill's own front matter credit, and the catalog's line for one without", async () => {
    serve({
      skills: [
        skill('code-simplifier', {
          credit: 'Adapted from code-simplifier plugin by Anthropic (Apache-2.0).',
          curatedBy: CURATED,
          origin: 'adapted',
        }),
        // A BAAM skill installed before its next release carries no front matter credit.
        skill('phi-deidentification'),
        skill('my-own-skill'),
      ],
    });
    render(<SkillsView />);
    for (const [name, credit] of [
      ['code-simplifier', 'Adapted from code-simplifier plugin by Anthropic (Apache-2.0).'],
      ['phi-deidentification', 'Adapted from medsci-skills by Aperivue (MIT).'],
    ]) {
      const card = await cardOf(name);
      expect(fact(card, CARD_COPY.madeBy)).toBe(madeBy(credit));
      expect(fact(card, CARD_COPY.curatedBy)).toBe(CURATOR);
      expect(within(card).queryByRole('button', { name: CREDITS_COPY.showProvenance })).toBeNull();
      await close(card);
    }
    expect(await cardOf('my-own-skill')).not.toHaveTextContent(/Curated|Adapted|Made by/);
  });

  // Only Biorouter's own root holds BAAM installs. The same names in another root are somebody
  // else's skills, and the catalog's line (and the lab's curator) would misname them.
  it("credits no skill outside Biorouter's own root by its BAAM name", async () => {
    serve({
      skills: [
        skill('skill-creator', {
          directory: '/home/.claude/skills/skill-creator',
          sourceRoot: '/home/.claude/skills',
          source: { kind: 'claudeHome', extension: null, label: 'Claude' },
        }),
        skill('python-scripting', {
          directory: '/home/.config/agents/skills/python-scripting',
          sourceRoot: '/home/.config/agents/skills',
          source: { kind: 'agentsHome', extension: null, label: 'Agents' },
        }),
        skill('r-scripting', {
          directory: '/work/.agents/skills/r-scripting',
          sourceRoot: '/work/.agents/skills',
          source: { kind: 'project', extension: null, label: 'Project' },
        }),
        skill('frontend-design', {
          directory: '/ext/biorroffice/skills/frontend-design',
          sourceRoot: '/ext/biorroffice/skills',
          source: { kind: 'extension', extension: 'biorroffice', label: 'BiorOffice' },
        }),
        skill('phi-deidentification'),
      ],
    });
    render(<SkillsView />);
    await showLocal();
    const credited = await cardOf('phi-deidentification');
    expect(fact(credited, CARD_COPY.curatedBy)).toBe(CURATOR);
    await close(credited);
    for (const name of ['skill-creator', 'python-scripting', 'r-scripting', 'frontend-design']) {
      const details = await cardOf(name);
      expect(details, name).not.toHaveTextContent(/Curated|Adapted|Made by|packaged for/);
      await close(details);
    }
  });

  it('credits no package that was installed from another repository', async () => {
    serve({
      skills: [skill('using-superpowers', { bundle: 'superpowers', slug: 'superpowers/using' })],
      bundles: [
        bundle('superpowers', ['using-superpowers'], {
          package: {
            id: 'superpowers',
            displayName: 'superpowers',
            sourceUrl: 'https://github.com/obra/superpowers',
            installer: 'repository',
          },
        }),
      ],
    });
    render(<SkillsView />);
    expect(await cardOf('superpowers')).not.toHaveTextContent(
      /Curated|Adapted|Made by|packaged for/
    );
  });

  it('names the extension a skill came with once, and puts Off first on every row', async () => {
    const off = { ...state, machineEnabled: false, effective: false };
    const source = { kind: 'extension', extension: 'bioroffice', label: 'BiorOffice' } as const;
    serve({
      skills: [
        skill('form-filler', {
          source,
          state: off,
          description: 'BiorOffice forms. Fills in a form.',
        }),
        skill('bioroffice-charts', { source, state: off, description: 'Draws a chart.' }),
        skill('margin-notes', {
          source,
          state: off,
          description: 'Reads the notes in a document.',
        }),
        skill('my-own-skill', { state: off, description: 'Mine.' }),
      ],
    });
    render(<SkillsView />);
    await showLocal();
    for (const [name, line] of [
      ['form-filler', 'Off · BiorOffice forms. Fills in a form.'],
      ['bioroffice-charts', 'Off · Draws a chart.'],
      ['margin-notes', 'Off · BiorOffice · Reads the notes in a document.'],
      ['my-own-skill', 'Off · Mine.'],
    ]) {
      const opener = (await rowOf(name)).querySelector('[data-library-open]');
      expect(opener).toHaveAccessibleDescription(line);
    }
  });
});

describe('a bundle of skills', () => {
  const NAME = 'wanjun-writing-skills';
  const EMAIL = 'wanjun-email-style';
  beforeEach(() => sessionStorage.removeItem('biorouter:library-folds'));

  async function openBundle() {
    const row = await rowOf(NAME);
    fireEvent.click(
      within(row).getByRole('button', { name: `Show the 6 skills in ${NAME}`, expanded: false })
    );
  }

  it('is one row that opens to its six skills, in the daemon’s order', async () => {
    const view = writingBundle([EMAIL, 'wanjun-slide-style']);
    serve({ ...view, skills: [...view.skills, skill('zotero')] });
    render(<SkillsView />);
    await rowOf(NAME);
    expect(rowNames()).toEqual([NAME, 'zotero']);
    expect(
      within(await rowOf(NAME)).getByRole('button', { name: NAME })
    ).toHaveAccessibleDescription(/^4 of 6 on · Wanjun Gu's shared writing voice/);

    await openBundle();
    expect(rowNames()).toEqual([NAME, ...view.bundles[0].skills, 'zotero']);
    const line = (name: string, kind: string) =>
      document
        .querySelector(`[data-skill-row="${kind}"] [aria-label="${name}"][data-library-open]`)
        ?.closest('[data-skill-row]');
    expect(line(EMAIL, 'member')).toHaveTextContent(/Off · Write or rewrite emails/);
    // A member is switched on its own, and offers no removal of what a link bundle holds.
    expect(within(line(EMAIL, 'member') as HTMLElement).getByRole('switch')).not.toBeChecked();
  });

  it('saves the bundle’s own choice for all of it, and a skill’s for one', async () => {
    serve(writingBundle([EMAIL]));
    render(<SkillsView />);
    const all = within(await rowOf(NAME)).getByRole('checkbox', { name: NAME });
    expect(all).toHaveAttribute('aria-checked', 'mixed');
    fireEvent.click(all);
    await waitFor(() => expect(mocks.overrides.get(NAME + '/')).toBe(true));

    await openBundle();
    fireEvent.click(await screen.findByRole('switch', { name: 'wanjun-slide-style' }));
    await waitFor(() => expect(mocks.overrides.get('wanjun-slide-style')).toBe(false));
  });

  it('opens one card for the bundle and one for a skill in it, with the command to type', async () => {
    serve(writingBundle());
    render(<SkillsView />);
    const card = await openCard(NAME);
    expect(within(card).getAllByRole('listitem')).toHaveLength(6);
    expect(card).not.toHaveTextContent(SKILLS_COPY.command);
    fireEvent.click(within(card).getByRole('button', { name: EMAIL }));
    const member = await screen.findByRole('dialog', { name: EMAIL });
    expect(fact(member, SKILLS_COPY.command)).toBe(SKILLS_COPY.command + ' /' + EMAIL);
  });

  it('offers no removal of a links bundle', async () => {
    serve(writingBundle());
    render(<SkillsView />);
    const { items } = await openRowMenu(NAME);
    expect(items).not.toContain(SKILLS_COPY.delete);
    expect(items).not.toContain(SKILLS_COPY.removeLink);
  });

  it('removes only the link of a linked skill, and says so first', async () => {
    const linked = skill('linked', {
      removal: 'link',
      sourceRoot: '/home/tester/.claude/skills',
      directory: '/home/tester/.claude/skills/linked',
    });
    serve({ skills: [linked] });
    mocks.removeSkillPackage.mockResolvedValue({ data: { id: 'linked' } });
    render(<SkillsView />);
    const { user, items } = await openRowMenu('linked');
    expect(items).not.toContain(SKILLS_COPY.delete);
    await user.click(screen.getByRole('menuitem', { name: SKILLS_COPY.removeLink }));
    const ask = await screen.findByRole('dialog');
    expect(ask).toHaveTextContent(
      "This removes the link in /home/tester/.claude/skills. The skill's own folder stays where it is."
    );
    await user.click(within(ask).getByRole('button', { name: SKILLS_COPY.confirmRemoveLink }));
    await waitFor(() =>
      expect(mocks.toastSuccess).toHaveBeenCalledWith(
        expect.objectContaining({ msg: SKILLS_COPY.linkRemoved })
      )
    );
  });

  it('shows the daemon’s own sentence when it refuses a removal', async () => {
    const sentence = 'linked is a link to another folder. Remove the link instead.';
    serve({ skills: [skill('linked')] });
    mocks.removeSkillPackage.mockRejectedValue(sentence);
    render(<SkillsView />);
    await deleteFromRow('linked');
    fireEvent.click(await screen.findByRole('button', { name: SKILLS_COPY.confirmDelete }));
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith(expect.objectContaining({ msg: sentence }))
    );
  });
});
