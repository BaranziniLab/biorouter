import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FALLBACK_REGISTRY } from '../baam/registry';
import { getExtensionScrollBehavior } from './ExtensionsView';
import { EXTENSIONS_COPY } from './copy';
import { startHere } from '../library/catalog';
import { EXTENSION_ROW_COPY } from '../settings/extensions/copy';
import { isMacPlatform, uiCopy } from '../ui/copy';
import { menuKeys } from '../../test/menuKeys';

const mocks = vi.hoisted(() => ({
  addExtension: vi.fn(async () => undefined),
  removeExtension: vi.fn(async () => undefined),
  getExtensions: vi.fn(async () => []),
  read: vi.fn<() => Promise<string | null>>(async () => null),
  getProviders: vi.fn<() => Promise<unknown[]>>(async () => []),
  extensionsList: [] as Array<Record<string, unknown>>,
}));

// `useConfig` THROWS outside a ConfigProvider and the context object itself is
// module-private, so it cannot be wrapped — the component must be given a
// mocked hook. Same shape as `settings/extensions/ExtensionsSection.test.tsx`,
// including `usePrivacyTiersEnabled`, which every extension card's
// `PrivacyBadge` reads off this same context and which throws rather than
// defaulting when a mock omits it.
// The credit lines have their own suite (`baam/creditSurfaces.test.tsx`); here they stay
// absent, so this spec sees what it saw before them and asks the daemon nothing.
vi.mock('../baam/credits', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../baam/credits')>()),
  useMarketplaceCredits: () => null,
}));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: mocks.extensionsList,
    addExtension: mocks.addExtension,
    removeExtension: mocks.removeExtension,
    getExtensions: mocks.getExtensions,
    read: mocks.read,
    getProviders: mocks.getProviders,
  }),
  usePrivacyTiersEnabled: () => true,
  useExtensionsListIfProvided: () => [],
}));

// `settings/extensions/index` re-exports the real extension-manager calls,
// which would hit the daemon.
vi.mock('../settings/extensions', () => ({
  toggleExtensionDefault: vi.fn(async () => undefined),
  activateExtensionDefault: vi.fn(async () => undefined),
  deleteExtension: vi.fn(async () => undefined),
}));

// Cross-page counts would load workflows and skills from the daemon.
vi.mock('../library/CrossMatches', () => ({ CrossMatches: () => null }));

import ExtensionsView from './ExtensionsView';

describe('getExtensionScrollBehavior', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    Reflect.deleteProperty(window, 'matchMedia');
  });

  it('uses instant scrolling when reduced motion is requested', () => {
    Object.defineProperty(window, 'matchMedia', {
      configurable: true,
      value: vi.fn(() => ({ matches: true }) as never),
    });

    expect(getExtensionScrollBehavior()).toBe('auto');
  });

  it('uses smooth scrolling otherwise', () => {
    Object.defineProperty(window, 'matchMedia', {
      configurable: true,
      value: vi.fn(() => ({ matches: false }) as never),
    });

    expect(getExtensionScrollBehavior()).toBe('smooth');
  });
});

/**
 * The page on the shared band (spec 3.11 / 3.10), in the DOM.
 *
 * ⚠ Asserted through the DOM rather than by grepping the source, for the reason
 * `schedule/SchedulesView.test.tsx` records: a source grep for `<PageHeader` passes on a view
 * that mounts the shared header AND has quietly grown a second title or a stray action beside
 * it. What jsdom cannot see (the 44px, the hairline, the drag rect) is measured in Chromium by
 * `Layout/pageBandGeometry.browser.test.tsx`.
 */
describe('ExtensionsView — the band', () => {
  beforeEach(() => {
    mocks.extensionsList = [];
    // `platform` is set rather than left absent so the shortcut assertions name a branch on
    // purpose instead of relying on jsdom happening to have no `window.electron` at all.
    Object.defineProperty(window, 'electron', {
      configurable: true,
      value: {
        platform: 'linux',
        on: vi.fn(() => vi.fn()),
        fetchRegistry: async () => ({
          registry: {
            ...FALLBACK_REGISTRY,
            extensions: [FALLBACK_REGISTRY.extensions[0]],
            skills: [],
          },
          fetchedAt: '2026-10-01T12:00:00Z',
          stale: false,
        }),
      },
    });
  });

  afterEach(() => {
    Reflect.deleteProperty(window, 'electron');
  });

  const view = () => (
    <MemoryRouter>
      <ExtensionsView onClose={vi.fn()} setView={vi.fn()} viewOptions={{}} />
    </MemoryRouter>
  );
  const renderView = () => render(view());
  const filterField = () => screen.getByRole('searchbox', { name: EXTENSIONS_COPY.filterLabel });

  it('has exactly one page title, in the band', async () => {
    renderView();

    const heading = await screen.findByRole('heading', { level: 1, name: 'Extensions' });
    expect(screen.getAllByRole('heading', { level: 1 })).toHaveLength(1);
    // The 2026-09-07 decision ("actions on their own line, nothing clickable on the title's
    // row") is reversed (spec 6.6): the band holds the title, its help and the actions on one
    // 44px line, so a button beside the title is now correct, not a defect.
    expect(screen.getByTestId('page-header')).toContainElement(heading);
  });

  it('keeps the explanation behind an InfoTip, with the shortcut on the filter instead', async () => {
    renderView();

    const info = await screen.findByRole('button', { name: 'About Extensions' });
    expect(info).toHaveAccessibleDescription(EXTENSIONS_COPY.info);
    expect(EXTENSIONS_COPY.info).toBe(
      'Extensions add tools, prompts and resources. What you turn on or off here applies to every new chat; to change one chat, use + in its composer.'
    );
    // No visible paragraph, and no "to search" sentence: the shortcut is the field's tooltip.
    expect(screen.queryByText(/to search/)).toBeNull();
    expect(screen.queryByText(/MCP extensions expand/)).toBeNull();
  });

  it('shows the filter in the band, and ⌘F / Ctrl+F focuses it', async () => {
    renderView();
    await screen.findByRole('heading', { level: 1, name: 'Extensions' });

    const field = filterField();
    expect(screen.getByTestId('page-header')).toContainElement(field);
    expect(field).not.toHaveFocus();

    const mac = isMacPlatform();
    fireEvent.keyDown(window, { key: 'f', metaKey: mac, ctrlKey: !mac });
    expect(field).toHaveFocus();
  });

  it('names the filter for what it filters, as its siblings do, and the tooltip starts the same way', async () => {
    const user = userEvent.setup({ delay: null });
    renderView();
    await screen.findByRole('heading', { level: 1, name: 'Extensions' });

    expect(EXTENSIONS_COPY.filterLabel).toBe('Search extensions and the marketplace');
    expect(filterField()).toHaveAccessibleName('Search extensions and the marketplace');

    await user.hover(filterField());
    const tooltip = await screen.findByRole('tooltip');
    expect(tooltip).toHaveTextContent(uiCopy.filterTooltip(EXTENSIONS_COPY.filterLabel));
    expect(tooltip.textContent).toMatch(/^Search extensions and the marketplace · /);
  });

  it('puts one Add menu in the band instead of three buttons', async () => {
    const user = userEvent.setup({ delay: null });
    renderView();

    const actions = (await screen.findByTestId('page-header')).querySelector(
      '.biorouter-page-header-actions'
    ) as HTMLElement;
    expect(actions).not.toBeNull();
    const add = within(actions).getByRole('button', { name: EXTENSIONS_COPY.add });
    // The three old labelled buttons are gone; their jobs are the menu's items. "Add extension"
    // now names the menu itself (every band primary is a verb and its object,
    // `Layout/pageBandLabels.test.ts`), so the old button of that name is gone when the only
    // button so named is the menu's trigger.
    expect(screen.getAllByRole('button', { name: 'Add extension' })).toEqual([add]);
    expect(add).toHaveAttribute('aria-haspopup', 'menu');
    for (const gone of ['Browse extensions', 'Add custom extension']) {
      expect(screen.queryByRole('button', { name: gone })).toBeNull();
    }

    await user.click(add);
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      [EXTENSIONS_COPY.browse, 'B'],
      [EXTENSIONS_COPY.fromFile, 'F'],
      [EXTENSIONS_COPY.custom, 'N'],
    ]);
  });

  it('gives an installed extension’s menu and the page’s own menu their letters', async () => {
    const user = userEvent.setup({ delay: null });
    Object.assign(window.electron, { checkExtensionUpdates: vi.fn(async () => []) });
    mocks.extensionsList = [
      {
        type: 'stdio',
        name: 'lab tools',
        description: '',
        cmd: 'uvx',
        args: ['lab-tools'],
        enabled: true,
      },
    ];
    renderView();

    await user.click(await screen.findByRole('button', { name: /^More actions for Lab/i }));
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Turn off', 'T'],
      [EXTENSION_ROW_COPY.configure, 'F'],
      [EXTENSION_ROW_COPY.remove, 'Backspace'],
      ['Show details', 'V'],
    ]);
    await user.keyboard('{Escape}');

    await user.click(screen.getByRole('button', { name: 'More extension actions' }));
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      ['Check for updates', 'K'],
      ['Refresh the marketplace', 'M'],
    ]);
  });

  /**
   * V7. The three buttons carried `className="flex items-center gap-2"`, and a bare `flex`
   * FLIPS `buttonVariants`' own `inline-flex` through tailwind-merge. jsdom runs no Tailwind, so
   * the class STRING is the only observable: the Add button must not carry it.
   */
  it('lets the Button primitive own its own layout', async () => {
    renderView();
    const add = await screen.findByRole('button', { name: EXTENSIONS_COPY.add });
    expect(add.className.split(/\s+/)).not.toContain('flex');
  });

  it('opens the custom and file dialogs from the menu', async () => {
    const user = userEvent.setup({ delay: null });
    renderView();

    await user.click(await screen.findByRole('button', { name: EXTENSIONS_COPY.add }));
    await user.click(screen.getByRole('menuitem', { name: EXTENSIONS_COPY.custom }));
    expect(
      await screen.findByRole('dialog', { name: EXTENSIONS_COPY.customTitle })
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));

    await user.click(screen.getByRole('button', { name: EXTENSIONS_COPY.add }));
    await user.click(screen.getByRole('menuitem', { name: EXTENSIONS_COPY.fromFile }));
    expect(await screen.findByRole('dialog', { name: 'Add extension' })).toBeInTheDocument();
  });

  it('clears the search and focuses the first marketplace result from the menu', async () => {
    const user = userEvent.setup({ delay: null });
    renderView();

    const listing = FALLBACK_REGISTRY.extensions[0];
    await screen.findByText(listing.name);
    fireEvent.change(filterField(), { target: { value: 'zzz' } });
    await user.click(await screen.findByRole('button', { name: EXTENSIONS_COPY.add }));
    await user.click(screen.getByRole('menuitem', { name: EXTENSIONS_COPY.browse }));
    await waitFor(() => expect(filterField()).toHaveValue(''));
    expect(screen.queryByRole('dialog')).toBeNull();
    await waitFor(() => expect(document.activeElement).toHaveAccessibleName(listing.name));
  });

  /**
   * The band is the window's drag region on this route (`routeOwnsTopBand`), so it must not
   * scroll away with a long list: it sits outside the scroller, which holds the rows.
   */
  it('keeps the band outside the scroller, so a long list never scrolls it away', async () => {
    mocks.extensionsList = [
      { type: 'stdio', name: 'medcp', description: 'Local MCP', enabled: true },
    ];
    renderView();

    const scroller = document.querySelector('[data-library-scroll]');
    expect(scroller).toBeInTheDocument();
    const band = screen.getByTestId('page-header');
    expect(scroller).not.toContainElement(band);
    expect(scroller).toContainElement(await screen.findByText('Local MCP'));
  });

  it('lists personal extensions and leaves out shipped capabilities', async () => {
    mocks.extensionsList = [
      { type: 'stdio', name: 'medcp', description: 'Local MCP', enabled: true },
      { type: 'stdio', name: 'spokeagent', description: 'SPOKE graph', enabled: false },
      // A shipped capability has no row here, so it is not counted.
      { type: 'platform', name: 'Workspace', description: 'Workspace Control', enabled: true },
      { type: 'platform', name: 'crew', description: 'Crew', bundled: true, enabled: true },
    ];
    renderView();

    await screen.findByText('Local MCP');
    expect(document.querySelectorAll('[data-extension-row]')).toHaveLength(2);
    expect(document.querySelector('[data-extension-name="spokeagent"]')).toHaveTextContent(
      'Off · SPOKE graph'
    );
    expect(screen.queryByText('Workspace Control')).toBeNull();
    expect(document.querySelector('[data-extension-name="crew"]')).toBeNull();
  });

  describe('an installed bundle', () => {
    const bundle = {
      type: 'stdio',
      name: 'medcp',
      description: 'Local MCP',
      enabled: true,
      cmd: 'uv',
      args: ['run', '--directory', '/data/extensions/medcp', 'medcp'],
    };
    const heading = (name: RegExp) => screen.queryByRole('heading', { name });

    it('waits for the first read of what is installed, then shows under Local', async () => {
      let answer!: (rows: unknown[]) => void;
      Object.assign(window.electron, {
        extensionUpdateInventory: () => new Promise((resolve) => (answer = resolve)),
      });
      mocks.extensionsList = [bundle];
      renderView();
      await screen.findByRole('heading', { name: 'Marketplace' });
      // Shown now it would sit under Personal and jump to Local when the read lands.
      expect(screen.getByRole('status', { name: 'Loading extensions' })).toBeInTheDocument();
      expect(screen.queryByText('Local MCP')).toBeNull();

      answer([{ key: 'k', name: 'medcp', folderName: 'medcp', version: '1.0.0' }]);
      expect(await screen.findByText('Local MCP')).toBeInTheDocument();
      expect(screen.queryByRole('status', { name: 'Loading extensions' })).toBeNull();
      expect(heading(/^Local/)).toBeInTheDocument();
      expect(heading(/^Personal/)).toBeNull();
    });

    it('waits for the configuration too, so nothing installed is offered to start with', async () => {
      const listing = FALLBACK_REGISTRY.extensions.find((e) => e.id === startHere.extension![0])!;
      const name = listing.extension_name ?? listing.id;
      Object.assign(window.electron, {
        fetchRegistry: async () => ({
          registry: FALLBACK_REGISTRY,
          fetchedAt: '2026-10-01T12:00:00Z',
          stale: false,
        }),
        extensionUpdateInventory: async () => [
          { key: 'k', name, folderName: listing.id, version: '1.0.0', registryId: listing.id },
        ],
      });
      mocks.extensionsList = [];
      const page = renderView();
      await screen.findByRole('heading', { name: 'Marketplace' });
      expect(screen.getByRole('status', { name: 'Loading extensions' })).toBeInTheDocument();

      mocks.extensionsList = [
        { ...bundle, name, args: ['run', '--directory', '/data/extensions/' + listing.id, name] },
      ];
      page.rerender(view());
      const picks = (await screen.findByRole('heading', { name: 'Start here' })).closest(
        'section'
      )!;
      await waitFor(() => expect(heading(/^Local/)).toBeInTheDocument());
      expect(within(picks).getAllByRole('listitem')).toHaveLength(6);
      expect(within(picks).queryByText(listing.name)).toBeNull();
      expect(within(picks).queryByText('Installed')).toBeNull();
    });

    it('shows the list anyway when an update in progress holds that read', async () => {
      Object.assign(window.electron, { extensionUpdateInventory: () => new Promise(() => {}) });
      mocks.extensionsList = [bundle];
      renderView();
      expect(screen.getByRole('status', { name: 'Loading extensions' })).toBeInTheDocument();
      expect(await screen.findByText('Local MCP')).toBeInTheDocument();
      expect(screen.queryByRole('status', { name: 'Loading extensions' })).toBeNull();
    });
  });

  it('opens the marketplace overview before downloading and returns there on Back', async () => {
    const user = userEvent.setup({ delay: null });
    const download = vi.fn(async () => ({ error: 'Download unavailable' }));
    Object.assign(window.electron, { downloadRegistryAsset: download });
    renderView();
    const listing = FALLBACK_REGISTRY.extensions[0];
    await user.click(await screen.findByRole('button', { name: 'Install ' + listing.name }));
    const overview = await screen.findByRole('dialog');
    const install = within(overview).getByRole('button', { name: 'Install' });
    expect(download).not.toHaveBeenCalled();
    await user.click(install);
    expect(await screen.findByText('Download unavailable')).toBeInTheDocument();
    expect(download).toHaveBeenCalledWith(listing.download);
    await user.click(screen.getByRole('button', { name: 'Back to marketplace' }));
    await waitFor(() =>
      expect(
        within(screen.getByRole('dialog')).getByRole('button', { name: 'Install' })
      ).toHaveFocus()
    );
    expect(download).toHaveBeenCalledTimes(1);
  });

  it('keeps the private badge and provider refusal visible on the configured row, and the publication on the badge', async () => {
    mocks.extensionsList = [
      { type: 'stdio', name: 'cdwagent', description: 'Configured extension', enabled: true },
    ];
    mocks.read.mockResolvedValueOnce('public-provider');
    mocks.getProviders.mockResolvedValueOnce([
      { name: 'public-provider', metadata: { display_name: 'Public Provider', tier: 'public' } },
    ]);
    renderView();
    const row = (await screen.findByText('Configured extension')).closest<HTMLElement>(
      '[data-extension-row]'
    )!;
    const badge = within(row).getByTestId('privacy-badge');
    expect(badge).toHaveAttribute('data-privacy', 'private');
    expect(badge).toHaveAccessibleDescription('Private: published on the Biorouter marketplace');
    // The chip is the one place the row says it, and the row's one explanation.
    expect(within(row).getAllByText('Private')).toHaveLength(1);
    expect(within(row).queryByRole('button', { name: /^About / })).toBeNull();
    await waitFor(() =>
      expect(row).toHaveTextContent('Judged against your default provider, Public Provider.')
    );
    expect(row).toHaveTextContent('Enabled, but unavailable in new chats');
  });

  it('filters the rows from the band, and says so when nothing matches', async () => {
    mocks.extensionsList = [
      { type: 'stdio', name: 'medcp', description: 'Local MCP', enabled: true },
      { type: 'stdio', name: 'spokeagent', description: 'SPOKE graph', enabled: true },
    ];
    renderView();
    await screen.findByText('Local MCP');

    fireEvent.change(filterField(), { target: { value: 'spoke' } });
    expect(document.querySelector('[data-extension-name="spokeagent"]')).toHaveTextContent(
      'SPOKE graph'
    );
    expect(screen.queryByText('Local MCP')).toBeNull();

    fireEvent.change(filterField(), { target: { value: 'zzz' } });
    const results = await screen.findByRole('region', { name: 'Search results' });
    expect(await within(results).findByText(/Nothing matches “zzz”/)).toBeInTheDocument();
    expect(within(results).getByRole('button', { name: EXTENSIONS_COPY.custom })).toBeEnabled();
  });
});
