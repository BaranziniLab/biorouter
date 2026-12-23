import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import BrowseExtensionsModal from './BrowseExtensionsModal';
import { BRXT_INSTALL_COPY } from '../brxtInstallCopy';
import { BROWSE_EXTENSIONS_COPY, CREDITS_COPY } from './copy';
import type { CreditsView } from './credits';
import { MARKETPLACE_EXTENSIONS } from './marketplace.fixture';
import type { BrxtEnvVar, BrxtManifest } from '../../types/brxt';

/**
 * Issue #116. **These tests render the REAL `BrxtInstallModal`.**
 *
 * The suite this replaces stubbed it out, and that is precisely why the bug it
 * is written for shipped: a mocked child cannot show you that the marketplace
 * route was rendering "Drop your .brxt file here" underneath a fully populated
 * manifest card. The handoff assertions the old suite made are kept — they are
 * still the DR-23 mechanism — but they are now made against what the installer
 * actually did with the handoff rather than against the props it was handed.
 */

const loadRegistry = vi.hoisted(() => vi.fn());
const useMarketplaceCredits = vi.hoisted(() => vi.fn<() => CreditsView | null>());

// Spread the real module rather than listing members: a partial factory means
// every export this component newly reaches for (`effectivePrivacy`,
// `catalogFreshnessLine`) arrives `undefined` and the modal dies at render, in a
// test that has nothing to say about either. Only the seam the test actually
// controls is replaced; the search is the real one, and no test here types a
// query, so every entry is listed.
vi.mock('./credits', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./credits')>()),
  useMarketplaceCredits,
}));

vi.mock('./registry', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./registry')>()),
  loadRegistry,
}));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ addExtension: vi.fn(), getExtensions: vi.fn(async () => []) }),
  // `PrivacyBadge` reads the master switch off this same context and fails
  // loudly if the mock omits it — see the warning in `ui/PrivacyBadge.tsx`.
  usePrivacyTiersEnabled: () => true,
}));

const activateExtensionDefault = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('../settings/extensions', () => ({ activateExtensionDefault }));

const upsertConfig = vi.hoisted(() => vi.fn(async () => ({ error: undefined })));
vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  upsertConfig,
}));

vi.mock('../../utils/userAction', () => ({ userActionHeaders: async () => ({}) }));

vi.mock('../../toasts', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../toasts')>()),
  toastService: { success: vi.fn(), error: vi.fn() },
}));

const envVar = (over: Partial<BrxtEnvVar> & { key: string }): BrxtEnvVar => ({
  required: false,
  auto_propagate: false,
  description: `${over.key} description`,
  secret: false,
  ...over,
});

const manifestWith = (env_vars: BrxtEnvVar[]): BrxtManifest => ({
  name: 'playwrightagent',
  display_name: 'Playwright Agent',
  description: 'Browser automation via Playwright.',
  version: '0.1.0',
  entry_point: 'main.py',
  repository: 'https://github.com/BaranziniLab/PlaywrightAgent',
  tools_count: 23,
  env_vars,
});

const REGISTRY_ENTRY = {
  id: 'playwright-agent',
  name: 'Playwright Agent',
  organization: 'Biorouter',
  version: '0.1.0',
  description: 'Browser automation',
  tags: [],
  download: 'https://example.test/playwright.brxt',
};

/** The single knob every test turns: what the bundle's manifest declares. */
function mockElectron(
  options: {
    validate?: () => Promise<unknown>;
    download?: () => Promise<unknown>;
    install?: () => Promise<unknown>;
  } = {}
) {
  const download = options.download ?? (async () => ({ path: '/tmp/playwright.brxt' }));
  const validate =
    options.validate ?? (async () => ({ manifest: manifestWith([]), skillsPreview: [] }));
  const install =
    options.install ??
    (async () => ({
      installDir: '/ext/biorouter-playwright',
      manifest: manifestWith([]),
      enrolled: true,
      enabled: true,
    }));
  const electron = {
    downloadRegistryAsset: vi.fn(download),
    validateBrxtBundle: vi.fn(validate),
    installBrxtBundle: vi.fn(install),
    getPathForFile: vi.fn(() => '/tmp/dropped.brxt'),
    openBrxtFilePicker: vi.fn(async () => null),
  };
  (window as unknown as { electron: unknown }).electron = electron;
  return electron;
}

function renderModal(over: Partial<Parameters<typeof BrowseExtensionsModal>[0]> = {}) {
  const props = {
    onClose: vi.fn(),
    onInstalled: vi.fn(),
    installedNames: new Set<string>(),
    ...over,
  };
  render(<BrowseExtensionsModal {...props} />);
  return props;
}

/** Click Add and wait for the installer's first step to settle. */
async function addAndWait(user: ReturnType<typeof userEvent.setup>) {
  await user.click(
    await screen.findByRole('button', { name: BROWSE_EXTENSIONS_COPY.addNamed('Playwright Agent') })
  );
}

// The local-file route is one line that is the control (`BRXT_INSTALL_COPY.dropZone` and
// `.dropZoneAnother`), a button whose accessible name adds the way in the drop does not show.
// Built from the copy, so a rewording cannot turn this absence check vacuous (WS-EXTENSIONS-1).
const LOCAL_FILE_CONTROLS = [
  BRXT_INSTALL_COPY.dropZone,
  BRXT_INSTALL_COPY.dropZoneAnother,
  BRXT_INSTALL_COPY.dropZoneName,
  BRXT_INSTALL_COPY.dropZoneAnotherName,
];

function expectNoLocalFileControls() {
  for (const line of LOCAL_FILE_CONTROLS) {
    expect(screen.queryByText(line)).toBeNull();
    expect(screen.queryByRole('button', { name: line })).toBeNull();
  }
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { electron?: unknown }).electron;
  vi.clearAllMocks();
});

beforeEach(() => {
  useMarketplaceCredits.mockReturnValue(null);
  loadRegistry.mockResolvedValue({
    live: true,
    registry: { extensions: [REGISTRY_ENTRY], skills: [] },
  });
  mockElectron();
});

describe('BrowseExtensionsModal — marketplace install (issue #116)', () => {
  it.each([
    { name: 'CDW', key: 'studyreader', state: 'unconfirmed' },
    { name: 'Data Warehouse', key: 'cdwagent', state: 'on' },
  ])(
    'uses the registry key for $name through download and review',
    async ({ name, key, state }) => {
      const user = userEvent.setup({ delay: null });
      const entry = { ...REGISTRY_ENTRY, name, extension_name: key, privacy: 'private' };
      loadRegistry.mockResolvedValue({ live: true, registry: { extensions: [entry], skills: [] } });
      let release!: (value: { path: string }) => void;
      mockElectron({
        download: () =>
          new Promise<{ path: string }>((resolve) => {
            release = resolve;
          }),
        validate: async () => ({ manifest: { ...manifestWith([]), name: key }, skillsPreview: [] }),
      });
      renderModal();

      const checkBadge = () => {
        const badge = screen.getByTestId('privacy-badge');
        expect(badge).toHaveAttribute('data-privacy', 'private');
        expect(badge).toHaveAttribute('data-enforcement', state);
      };
      const add = await screen.findByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.addNamed(name),
      });
      checkBadge();
      await user.click(add);
      await screen.findByText(BRXT_INSTALL_COPY.downloading(name));
      checkBadge();

      release({ path: '/tmp/fixture.brxt' });
      await screen.findByRole('button', { name: BRXT_INSTALL_COPY.installExtension });
      checkBadge();
      if (state === 'unconfirmed') {
        expect(screen.queryByText(/only private models/i)).toBeNull();
        expect(screen.getByText(/confirm that access is limited to private models/)).toBeVisible();
      }
    }
  );

  it('never shows local-file controls once a marketplace extension is chosen', async () => {
    const user = userEvent.setup();
    renderModal();

    await addAndWait(user);

    // The header names the extension the user picked, not the generic
    // "Add extension" the file route uses.
    expect(await screen.findByText('Install Playwright Agent')).toBeInTheDocument();
    await screen.findByText('From the Biorouter marketplace');
    expectNoLocalFileControls();
  });

  it('shows late credit for the selected registry entry through configuration', async () => {
    const user = userEvent.setup();
    let release: (value: { path: string }) => void = () => {};
    mockElectron({
      download: () =>
        new Promise<{ path: string }>((resolve) => {
          release = resolve;
        }),
      validate: async () => ({
        manifest: manifestWith([envVar({ key: 'PLAYWRIGHT_TOKEN', required: true })]),
        skillsPreview: [],
      }),
    });
    const props = { onClose: vi.fn(), onInstalled: vi.fn(), installedNames: new Set<string>() };
    const { rerender } = render(<BrowseExtensionsModal {...props} />);

    await addAndWait(user);
    await screen.findByText(BRXT_INSTALL_COPY.downloading(REGISTRY_ENTRY.name));
    expect(document.querySelector('[data-credit-line]')).toBeNull();

    const line = 'Made by the registry contributor.';
    const curator = 'Curated by the registry maintainer.';
    useMarketplaceCredits.mockReturnValue({
      curatedBy: curator,
      extensions: {
        [REGISTRY_ENTRY.id]: { line },
        playwrightagent: { line: 'Different registry entry.' },
      },
      skills: {},
      source: 'live',
    });
    rerender(<BrowseExtensionsModal {...props} />);

    const creditLine = () => screen.getByText(line, { selector: '[data-credit-line]' });
    expect(creditLine()).toBeVisible();
    expect(screen.queryByText('Different registry entry.')).toBeNull();
    expect(
      screen.getByRole('button', {
        name: `About ${CREDITS_COPY.curatorLabel(REGISTRY_ENTRY.name)}`,
      })
    ).toHaveAccessibleDescription(curator);

    release({ path: '/tmp/playwright.brxt' });
    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));
    expect(await screen.findByText('Configure Playwright Agent')).toBeInTheDocument();
    expect(creditLine()).toBeVisible();
  });

  it('shows a downloading state before the bundle arrives, and no file controls in it', async () => {
    const user = userEvent.setup();
    let release: (value: { path: string }) => void = () => {};
    mockElectron({
      download: () =>
        new Promise<{ path: string }>((resolve) => {
          release = resolve;
        }),
    });
    renderModal();

    await addAndWait(user);

    expect(await screen.findByText(/Downloading Playwright Agent…/i)).toBeInTheDocument();
    expectNoLocalFileControls();

    release({ path: '/tmp/playwright.brxt' });
    await screen.findByRole('button', { name: 'Install extension' });
  });

  it('offers "Install extension" — not "Next: configure" — when the manifest declares no variables', async () => {
    const user = userEvent.setup();
    const electron = mockElectron();
    const props = renderModal();

    await addAndWait(user);

    const install = await screen.findByRole('button', { name: 'Install extension' });
    expect(screen.queryByRole('button', { name: /Next: configure/i })).toBeNull();
    expect(await screen.findByText(/0 required env vars/i)).toBeInTheDocument();

    await user.click(install);

    await waitFor(() => expect(electron.installBrxtBundle).toHaveBeenCalled());
    // Issue #56 Task 43 (DR-23): the registry id and download URL still reach
    // the install — now asserted where they are actually consumed.
    expect(electron.installBrxtBundle).toHaveBeenCalledWith(
      '/tmp/playwright.brxt',
      'biorouter-playwright',
      {
        registryId: 'playwright-agent',
        sourceUrl: 'https://example.test/playwright.brxt',
      },
      {
        reviewedManifest: manifestWith([]),
        values: {},
      }
    );
    await waitFor(() => expect(props.onInstalled).toHaveBeenCalled());
    expect(props.onClose).toHaveBeenCalled();
  });

  it('routes a manifest with required variables to a configuration form that gates Install', async () => {
    const user = userEvent.setup();
    const electron = mockElectron({
      validate: async () => ({
        manifest: manifestWith([envVar({ key: 'PLAYWRIGHT_TOKEN', required: true, secret: true })]),
        skillsPreview: [],
      }),
    });
    renderModal();

    await user.click(
      await screen.findByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.addNamed('Playwright Agent'),
      })
    );
    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));

    expect(await screen.findByText('Configure Playwright Agent')).toBeInTheDocument();
    const field = screen.getByLabelText(/PLAYWRIGHT_TOKEN/);
    // A secret is masked in the form it is typed into.
    expect(field).toHaveAttribute('type', 'password');
    // Pressable (Crew's dialogs): pressed with the token empty, it installs nothing and says so.
    const install = screen.getByRole('button', { name: 'Install extension' });
    expect(install).toBeEnabled();
    await user.click(install);
    expect(electron.installBrxtBundle).not.toHaveBeenCalled();
    expect(await screen.findByText(BRXT_INSTALL_COPY.valueRequired)).toBeVisible();

    await user.type(field, 'a-token');
    await user.click(screen.getByRole('button', { name: 'Install extension' }));
    await waitFor(() => expect(electron.installBrxtBundle).toHaveBeenCalled());
  });

  it('names optional-only configuration as optional and shows the fields without a disclosure', async () => {
    const user = userEvent.setup();
    mockElectron({
      validate: async () => ({
        manifest: manifestWith([envVar({ key: 'PLAYWRIGHT_HEADLESS', default: 'true' })]),
        skillsPreview: [],
      }),
    });
    renderModal();

    await user.click(
      await screen.findByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.addNamed('Playwright Agent'),
      })
    );

    // Not "Next: configure": nothing here is required.
    const next = await screen.findByRole('button', { name: 'Next: optional settings' });
    await user.click(next);

    expect(await screen.findByLabelText('PLAYWRIGHT_HEADLESS')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Show 1 optional variable/i })).toBeNull();
    // Nothing is required, so Install is reachable immediately.
    expect(screen.getByRole('button', { name: 'Install extension' })).toBeEnabled();
  });

  it('offers Retry and Back to marketplace when validation fails, never a drop zone', async () => {
    const user = userEvent.setup();
    const electron = mockElectron({
      validate: vi
        .fn()
        .mockResolvedValueOnce({ error: 'manifest.json is not valid JSON' })
        .mockResolvedValue({ manifest: manifestWith([]), skillsPreview: [] }),
    });
    renderModal();

    await addAndWait(user);

    expect(await screen.findByText('manifest.json is not valid JSON')).toBeInTheDocument();
    expectNoLocalFileControls();
    expect(screen.getByRole('button', { name: 'Back to marketplace' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await screen.findByRole('button', { name: 'Install extension' });
    expect(electron.validateBrxtBundle).toHaveBeenCalledTimes(2);
  });

  /// `biorouter serve` answers the download with both keys, one of them null,
  /// and `'error' in dl` read every such answer as a failure — so the bundle
  /// the installer was handed had no path at all.
  it("installs the downloaded bundle when the answer carries a null error (serve's shape)", async () => {
    const user = userEvent.setup();
    const electron = mockElectron({
      download: async () => ({ path: '/tmp/playwright.brxt', error: null }),
    });
    renderModal();

    await addAndWait(user);
    await user.click(await screen.findByRole('button', { name: 'Install extension' }));

    await waitFor(() => expect(electron.installBrxtBundle).toHaveBeenCalled());
    expect(electron.installBrxtBundle).toHaveBeenCalledWith(
      '/tmp/playwright.brxt',
      expect.anything(),
      expect.anything(),
      { reviewedManifest: manifestWith([]), values: {} }
    );
  });

  it('offers Retry when the download fails, and re-downloads on Retry', async () => {
    const user = userEvent.setup();
    const electron = mockElectron({
      download: vi
        .fn()
        .mockResolvedValueOnce({ error: 'Network unreachable' })
        .mockResolvedValue({ path: '/tmp/playwright.brxt' }),
    });
    renderModal();

    await addAndWait(user);

    expect(await screen.findByText('Network unreachable')).toBeInTheDocument();
    expectNoLocalFileControls();

    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await screen.findByRole('button', { name: 'Install extension' });
    expect(electron.downloadRegistryAsset).toHaveBeenCalledTimes(2);
  });

  it('discards a late download after Back even if the same listing is open again', async () => {
    const user = userEvent.setup();
    function pendingDownload() {
      let resolve!: (value: { path: string }) => void;
      const promise = new Promise<{ path: string }>((done) => {
        resolve = done;
      });
      return { promise, resolve };
    }
    const first = pendingDownload();
    const second = pendingDownload();
    const electron = mockElectron({
      download: vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise),
    });
    renderModal();
    await addAndWait(user);
    await user.click(await screen.findByRole('button', { name: 'Back to marketplace' }));
    await addAndWait(user);
    await act(async () => {
      first.resolve({ path: '/tmp/stale.brxt' });
      await first.promise;
    });
    expect(electron.validateBrxtBundle).not.toHaveBeenCalled();
    await act(async () => {
      second.resolve({ path: '/tmp/current.brxt' });
      await second.promise;
    });
    await screen.findByRole('button', { name: 'Install extension' });
    expect(electron.validateBrxtBundle).toHaveBeenCalledTimes(1);
    expect(electron.validateBrxtBundle).toHaveBeenCalledWith('/tmp/current.brxt');
  });

  it('returns to the marketplace list on Back, without installing and without closing it', async () => {
    const user = userEvent.setup();
    const electron = mockElectron();
    const props = renderModal();

    await addAndWait(user);
    await screen.findByRole('button', { name: 'Install extension' });

    await user.click(screen.getByRole('button', { name: 'Back to marketplace' }));

    await waitFor(() => expect(screen.getByText('Browse extensions')).toBeInTheDocument());
    expect(electron.installBrxtBundle).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
    expect(props.onInstalled).not.toHaveBeenCalled();
  });

  it('returns to the marketplace list on Escape, not to a file-drop step', async () => {
    const user = userEvent.setup();
    const props = renderModal();

    await addAndWait(user);
    await screen.findByRole('button', { name: 'Install extension' });

    await user.keyboard('{Escape}');

    await waitFor(() => expect(screen.getByText('Browse extensions')).toBeInTheDocument());
    expect(props.onClose).not.toHaveBeenCalled();
  });
});

describe('BrowseExtensionsModal — installed rows (issue #116)', () => {
  it('offers Configure on an installed row and hands back the registry entry', async () => {
    const user = userEvent.setup();
    const onConfigureInstalled = vi.fn();
    renderModal({
      installedNames: new Set(['playwright agent']),
      onConfigureInstalled,
    });

    const row = (await screen.findByText('Playwright Agent')).closest('[data-marketplace-row]');
    expect(row).not.toBeNull();
    expect(within(row as HTMLElement).getByText('Installed')).toBeInTheDocument();

    await user.click(
      within(row as HTMLElement).getByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.configureNamed('Playwright Agent'),
      })
    );
    expect(onConfigureInstalled).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'playwright-agent' })
    );
  });

  it('keeps the inert badge when the surface has nowhere to send the user', async () => {
    renderModal({ installedNames: new Set(['playwright agent']) });

    await screen.findByText('Installed');
    expect(
      screen.queryByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.configureNamed('Playwright Agent'),
      })
    ).toBeNull();
  });
});

/** The extension names the list shows, top to bottom. */
function shownExtensionNames(): string[] {
  return Array.from(document.querySelectorAll('[data-marketplace-row]')).map(
    (row) => row.querySelector('[data-marketplace-title]')?.textContent ?? ''
  );
}

/// Finding F5 in the extensions catalog: the phrase occurs in no field
/// verbatim, so the whole-phrase matcher this replaced listed nothing for it.
/// The ranking itself is pinned in `search.test.ts`; this pins that the list
/// on screen is the ranked one.
describe('BrowseExtensionsModal — a multi-word search (finding F5)', () => {
  it('lists what the phrase matches, best match first', async () => {
    loadRegistry.mockResolvedValue({
      live: true,
      registry: { extensions: MARKETPLACE_EXTENSIONS, skills: [] },
    });
    const user = userEvent.setup();
    renderModal();

    await screen.findByText('SPOKEAgent');
    expect(shownExtensionNames()).toEqual([
      'CDWAgent',
      'SPOKEAgent',
      'CodeGraph Agent',
      'PrimeKGAgent',
    ]);

    await user.type(
      screen.getByRole('textbox', { name: BROWSE_EXTENSIONS_COPY.searchLabel }),
      'SPOKE knowledge graph'
    );

    expect(shownExtensionNames()).toEqual(['SPOKEAgent', 'PrimeKGAgent', 'CodeGraph Agent']);
  });
});

/// A list of identical "Add" buttons tells a screen reader nothing about which row each one
/// belongs to, so the visible word stays short and the button's name carries the row.
describe('BrowseExtensionsModal — each row action names its extension', () => {
  it('names every Add button by its extension and keeps the visible word short', async () => {
    loadRegistry.mockResolvedValue({
      live: true,
      registry: { extensions: MARKETPLACE_EXTENSIONS, skills: [] },
    });
    renderModal();

    await screen.findByText('SPOKEAgent');
    const adds = screen.getAllByRole('button', { name: /^Add / });
    expect(adds.map((button) => button.getAttribute('aria-label'))).toEqual(
      shownExtensionNames().map((name) => BROWSE_EXTENSIONS_COPY.addNamed(name))
    );
    for (const button of adds) expect(button).toHaveTextContent(/^Add$/);
    expect(screen.queryByRole('button', { name: 'Add' })).toBeNull();
  });
});

/**
 * The gptr rename. BAAM keeps listing gptr Agent under its registry id `gptragent` (ids never
 * move), while an install made or migrated by this release is configured as `gptr`. The row must
 * still read Installed, or a person is offered a second install of what they already have.
 */
describe('BrowseExtensionsModal: an extension installed under its new id', () => {
  const GPTRAGENT_ROW = {
    id: 'gptragent',
    name: 'gptr Agent',
    organization: 'Broccolito · UCSF',
    version: 'v0.1.2',
    description: 'Work inside an R session you already have open.',
    tags: [],
    github: 'https://github.com/Broccolito/GptrAgent',
    download: 'https://github.com/Broccolito/GptrAgent/releases/download/v0.1.2/gptragent.brxt',
    filename: 'gptragent.brxt',
    privacy: 'public',
    extension_name: 'gptragent',
  };

  beforeEach(() => {
    loadRegistry.mockResolvedValue({
      live: true,
      registry: { extensions: [GPTRAGENT_ROW, REGISTRY_ENTRY], skills: [] },
    });
  });

  it('reads Installed on the gptragent row when gptr is configured', async () => {
    renderModal({ installedNames: new Set(['gptr']) });

    const row = (await screen.findByText('gptr Agent')).closest('[data-marketplace-row]');
    expect(within(row as HTMLElement).getByText('Installed')).toBeInTheDocument();
    expect(
      within(row as HTMLElement).queryByRole('button', {
        name: BROWSE_EXTENSIONS_COPY.addNamed('gptr Agent'),
      })
    ).toBeNull();
    // Only the renamed extension: an unrelated row still offers Add.
    const other = screen.getByText('Playwright Agent').closest('[data-marketplace-row]');
    expect(within(other as HTMLElement).queryByText('Installed')).toBeNull();
  });

  it('still reads Installed for a config not yet moved off the old id', async () => {
    renderModal({ installedNames: new Set(['gptragent']) });

    const row = (await screen.findByText('gptr Agent')).closest('[data-marketplace-row]');
    expect(within(row as HTMLElement).getByText('Installed')).toBeInTheDocument();
  });
});
