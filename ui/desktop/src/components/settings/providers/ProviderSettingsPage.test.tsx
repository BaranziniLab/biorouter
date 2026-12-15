import { createPortal } from 'react-dom';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import ProviderSettings from './ProviderSettingsPage';
import { getTitlebarControlInset } from '../../Layout/TitlebarControls';
import { providerPageCopy } from './copy';
import { KEY_STORAGE_NOTICE } from './modal/subcomponents/SecureStorageNotice';
import { PAGE_MOUNT_PROVIDER_CATALOG } from '../../../utils/providerCatalogRead';

/**
 * The provider page's band (codex simplicity redesign, spec 3.13; vision round 1, V4-14 and
 * V4-29): the shared 44px band, Back as its icon action, a 14px title whose InfoTip says where keys
 * are kept (and, on first run, that the choice is not final), and the catalog's three tabs drawn
 * into the band's tab slot. No paragraph under the title. The catalog it hosts has its own suites.
 */

const mocks = vi.hoisted(() => ({
  getProviders: vi.fn(),
  providersList: [] as { name: string }[],
  read: vi.fn(),
  upsert: vi.fn(),
}));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({
    getProviders: mocks.getProviders,
    providersList: mocks.providersList,
    read: mocks.read,
    upsert: mocks.upsert,
  }),
}));

// The catalog draws its tab list into the band's slot (`tabsHost`); the stand-in does the same
// with a marker, which is what proves the slot is the band's.
vi.mock('./ProviderCatalog', () => ({
  default: ({
    mode,
    tabsHost,
    loading,
    holdUntilSettled,
    configuredProvider,
    alsoInUse = [],
    providers,
  }: {
    mode: string;
    tabsHost?: HTMLElement | null;
    loading?: boolean;
    holdUntilSettled?: boolean;
    configuredProvider?: string | null;
    alsoInUse?: readonly string[];
    providers: { name: string }[];
  }) => (
    <div
      data-testid="catalog"
      data-loading={String(Boolean(loading))}
      data-providers={providers.map(({ name }) => name).join(',')}
      data-hold={String(Boolean(holdUntilSettled))}
      data-configured={configuredProvider === undefined ? 'unread' : String(configuredProvider)}
      data-also-in-use={alsoInUse.join(',')}
    >
      {mode}
      {tabsHost ? createPortal(<span data-testid="tabs-marker" />, tabsHost) : null}
    </div>
  ),
}));

vi.mock('../../onboarding/CommercialSetupCard', () => ({
  persistDetectedProviderSetup: vi.fn(),
}));

function renderPage(isOnboarding: boolean) {
  return render(
    <MemoryRouter>
      <ProviderSettings onClose={vi.fn()} isOnboarding={isOnboarding} />
    </MemoryRouter>
  );
}

describe('the provider page', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.getProviders.mockResolvedValue([]);
    mocks.providersList = [];
    mocks.read.mockResolvedValue('');
  });

  it('outside first run is a band with the title and where keys are kept behind its InfoTip', async () => {
    renderPage(false);
    expect(await screen.findByTestId('catalog')).toHaveTextContent('settings');
    expect(mocks.getProviders).toHaveBeenCalledWith(false);

    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent(providerPageCopy.title);
    const tip = screen.getByRole('button', { name: `About ${providerPageCopy.title}` });
    expect(tip).toBeInTheDocument();
    // The key notice is reachable from the page without a hover (the tip's hidden description).
    expect(tip).toHaveAccessibleDescription(KEY_STORAGE_NOTICE);
    expect(screen.getByText(KEY_STORAGE_NOTICE)).toBeInTheDocument();
    // No description paragraph under the title.
    expect(screen.queryByText(/Configure your AI model providers/)).toBeNull();
  });

  it('shows cached rows while one background refresh picks up provider changes', async () => {
    mocks.providersList = [{ name: 'codex@cached' }];
    mocks.getProviders.mockReturnValue(new Promise(() => {}));
    const { rerender } = renderPage(false);

    const catalog = screen.getByTestId('catalog');
    expect(catalog).toHaveAttribute('data-loading', 'false');
    expect(catalog).toHaveAttribute('data-providers', 'codex@cached');
    // A list asked within the last second will do: the page follows no write of its own.
    expect(mocks.getProviders).toHaveBeenCalledExactlyOnceWith(PAGE_MOUNT_PROVIDER_CATALOG);

    mocks.providersList = [{ name: 'codex@cached' }, { name: 'codex@created-in-cli' }];
    rerender(
      <MemoryRouter>
        <ProviderSettings onClose={vi.fn()} isOnboarding={false} />
      </MemoryRouter>
    );

    expect(catalog).toHaveAttribute('data-providers', 'codex@cached,codex@created-in-cli');
    expect(mocks.getProviders).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(catalog).toHaveAttribute('data-configured', 'null'));
  });

  it('during first run says nothing under the title: the lead is the InfoTip’s', async () => {
    renderPage(true);
    expect(await screen.findByTestId('catalog')).toHaveTextContent('onboarding');

    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent(
      providerPageCopy.onboardingTitle
    );
    // V4-29: a visible line that restated the title is gone. What it said, that the choice is not
    // final, sits ahead of where keys are kept in the same tip, and is still read with the control.
    const tip = screen.getByRole('button', { name: `About ${providerPageCopy.onboardingTitle}` });
    expect(tip).toHaveAccessibleDescription(
      `${providerPageCopy.onboardingHelp} ${KEY_STORAGE_NOTICE}`
    );
    expect(screen.queryByText('Pick where your models run.', { exact: false })).toBeNull();
    const band = screen.getByTestId('page-header');
    expect(band.parentElement?.querySelectorAll('p')).toHaveLength(0);
  });

  it('is one band: Back is its icon action and the catalog’s tabs sit in its tab slot', async () => {
    const onClose = vi.fn();
    const user = userEvent.setup();
    render(
      <MemoryRouter>
        <ProviderSettings onClose={onClose} isOnboarding={false} />
      </MemoryRouter>
    );
    const band = screen.getByTestId('page-header');
    // The tab list is drawn into the band, not beside the rows.
    expect(await screen.findByTestId('tabs-marker')).toBeInTheDocument();
    expect(band).toContainElement(screen.getByTestId('tabs-marker'));
    expect(band.querySelector('.br-provider-band-tabs-host')).not.toBeNull();

    await user.click(screen.getByRole('button', { name: 'Back' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('starts the band at the top edge: there is no spacer under the titlebar strip (V4-14)', async () => {
    const { container } = renderPage(false);
    await screen.findByTestId('catalog');
    const root = container.firstElementChild as HTMLElement;
    // The band is the page's first child. A 32px spacer stood there for the strip, which put the
    // band at y=32 and made the page 76px of chrome where Settings has 44.
    expect(root.firstElementChild).toBe(screen.getByTestId('page-header'));
    expect(container.querySelector('.br-provider-page-strip')).toBeNull();
  });

  describe('the band’s leading edge clears the window controls (V4-14)', () => {
    const setPlatform = (platform: string | undefined) => {
      Object.defineProperty(window, 'electron', {
        configurable: true,
        // `on` is what the band's mouse-Back listener asks of the bridge.
        value: platform === undefined ? undefined : { platform, on: () => () => {} },
      });
    };
    const lead = (container: HTMLElement) =>
      (container.firstElementChild as HTMLElement).style.getPropertyValue(
        '--br-provider-band-lead'
      );

    afterEach(() => setPlatform(undefined));

    it('reserves the traffic lights on macOS, and nothing a browser or another desktop needs', async () => {
      setPlatform('darwin');
      const mac = renderPage(false);
      await screen.findByTestId('catalog');
      // The first control starts where the chat header's collapsed sidebar starts its own.
      expect(lead(mac.container)).toBe(`${getTitlebarControlInset(true)}px`);
      expect(lead(mac.container)).toBe('100px');
      mac.unmount();

      setPlatform('linux');
      const linux = renderPage(false);
      await screen.findByTestId('catalog');
      expect(lead(linux.container)).toBe(`${getTitlebarControlInset(false)}px`);
      expect(lead(linux.container)).toBe('16px');
    });

    it('assumes macOS when the platform is not reported, as the app shell does', async () => {
      setPlatform(undefined);
      const { container } = renderPage(true);
      await screen.findByTestId('catalog');
      expect(lead(container)).toBe('100px');
    });
  });

  it('stands on the same ground as every other view', async () => {
    const { container } = renderPage(false);
    await screen.findByTestId('catalog');
    const root = container.firstElementChild as HTMLElement;
    expect(root.className).toContain('bg-background-canvas');
    expect(root.className).not.toContain('bg-background-muted');
  });

  // FR-R1-1: the catalog is mounted at once, so its coding-agent probe runs while the list loads,
  // and it draws the skeleton itself until it knows which tab opens (`holdUntilSettled`). The
  // skeleton and the hold are the catalog's own suite's (ProviderCatalog.test, "settling").
  it('mounts the catalog while the providers load, told that they are loading and to hold its tab', async () => {
    mocks.getProviders.mockReturnValue(new Promise(() => {}));
    let release!: (value: string) => void;
    mocks.read.mockImplementation((key: string) =>
      key === 'BIOROUTER_PROVIDER'
        ? new Promise((resolve) => (release = resolve))
        : Promise.resolve(key === 'BIOROUTER_WORKER_PROVIDER' ? 'openai' : null)
    );
    renderPage(false);
    const catalog = screen.getByTestId('catalog');
    expect(catalog).toHaveAttribute('data-loading', 'true');
    expect(catalog).toHaveAttribute('data-hold', 'true');
    // The bound provider is not read yet, which the catalog is told rather than shown `null`.
    expect(catalog).toHaveAttribute('data-configured', 'unread');
    release('versa_azure');
    await waitFor(() => expect(catalog).toHaveAttribute('data-configured', 'versa_azure'));
    // With it, the other providers in use, which the catalog leads with too.
    expect(catalog).toHaveAttribute('data-also-in-use', 'openai');
  });
});
