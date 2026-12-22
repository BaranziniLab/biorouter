import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { BrxtManifest } from '../types/brxt';

/**
 * `BrxtInstallModal` reaches for the live config on mount; nothing here installs
 * anything, so the context is stubbed down to the one member the component
 * closes over.
 */
const getExtensions = vi.hoisted(() => vi.fn(async () => []));
const tiers = vi.hoisted(() => ({ enabled: true }));
vi.mock('./ConfigContext', () => ({
  useConfig: () => ({ getExtensions }),
  // `PrivacyBadge` reads the master switch off this same context and fails loudly
  // if the mock omits it — see the warning in `ui/PrivacyBadge.tsx`.
  usePrivacyTiersEnabled: () => tiers.enabled,
}));

import { BrxtInstallModal } from './BrxtInstallModal';
import { BRXT_INSTALL_COPY as COPY } from './brxtInstallCopy';
import { rememberPrivateExtensionKeys } from './baam/privateSet';
import { toastService } from '../toasts';

const MANIFEST: BrxtManifest = {
  name: 'playwrightagent',
  display_name: 'Playwright Agent',
  description: 'Browser automation via Playwright.',
  version: '0.1.0',
  entry_point: 'main.py',
  repository: 'https://github.com/BaranziniLab/PlaywrightAgent',
  tools_count: 23,
  env_vars: [],
};

afterEach(() => {
  cleanup();
  delete (window as unknown as { electron?: unknown }).electron;
  getExtensions.mockClear();
});

describe('BrxtInstallModal — issue #56 §13.5', () => {
  it('the brxt install modal says the resulting badge out loud', () => {
    // The plan wrote `render(<BrxtInstallModal manifest={{ name: 'anything' }} />)`.
    // There is no `manifest` prop — the component derives the manifest from the
    // dropped file — so the real props are passed instead. The assertions are
    // the plan's, unchanged: the disclosure has to be on screen BEFORE a file is
    // chosen, because "always Public" is a property of the install route, not of
    // whatever bundle the user is about to pick.
    render(<BrxtInstallModal onClose={() => {}} onInstalled={() => {}} />);
    expect(screen.getByText(/always Public/i)).toBeInTheDocument();
    expect(
      screen.getByText(/including commercial models hosted outside your institution/i)
    ).toBeInTheDocument();
  });

  /**
   * ⚠ **This modal is not only the file-drop route.** `BrowseExtensionsModal`
   * downloads a marketplace `.brxt` and then renders THIS component — so the
   * browse row can show a Private badge, the install confirmation say "always
   * Public", and Settings badge it Private afterwards. Three screens, two
   * answers, one install.
   *
   * The task's own Step 3 names the other half of the same contradiction: a
   * hand-installed extension NAMED `ucsfomopagent` inherits the private badge,
   * "fail-closed, and fine" — which is only fine if the modal does not promise
   * the opposite first.
   *
   * The disclosure is therefore about the RESULT and not about the route, and
   * once a manifest is in hand the result is knowable: `classifyExtension` is
   * the same union every other privacy surface in the app reads.
   */
  it('says Private when that is the badge the install will actually produce', async () => {
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({
        manifest: {
          name: 'ucsfomopagent',
          display_name: 'UCSF OMOP',
          description: 'OMOP clinical database',
          version: '1.0.0',
          entry_point: 'main.py',
          repository: 'https://github.com/BaranziniLab/UCSFOMOPAgent',
          env_vars: [],
        },
        skillsPreview: [],
      })),
    };

    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/ucsfomopagent.brxt"
      />
    );

    expect(await screen.findByText(/only private models/i)).toBeInTheDocument();
    expect(screen.queryByText(/always Public/i)).toBeNull();
  });

  // With the master switch off the daemon runs no privacy gate, so the promise above is false and
  // the badge beside it already reads "enforcement off".
  it.each(['ucsfomopagent', 'studyreader'])(
    'promises %s no limit while privacy tiers are off',
    async (name) => {
      rememberPrivateExtensionKeys(['studyreader']);
      tiers.enabled = false;
      onTestFinished(() => {
        tiers.enabled = true;
        localStorage.clear();
      });
      (window as unknown as { electron: unknown }).electron = {
        validateBrxtBundle: vi.fn(async () => ({
          manifest: { ...MANIFEST, name },
          skillsPreview: [],
        })),
      };

      render(
        <BrxtInstallModal
          onClose={() => {}}
          onInstalled={() => {}}
          preloadedFilePath={`/tmp/${name}.brxt`}
        />
      );

      expect(
        await screen.findByText('Privacy tiers are off, so any model can call this extension.')
      ).toBeInTheDocument();
      expect(screen.getByTestId('privacy-badge')).toHaveTextContent('Private (enforcement off)');
      expect(screen.queryByText(/private models/i)).toBeNull();
    }
  );

  /**
   * Issue #116. The marketplace row's badge is the only tier available while
   * the bundle is still downloading, and the installer opens on top of that
   * row — so it must not answer the question differently from the screen the
   * user just clicked.
   */
  it('carries the marketplace row badge through the download, before any manifest exists', () => {
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        origin={{
          kind: 'marketplace',
          registrySource: { registryId: 'ucsfomopagent-1.0.0' },
          credit: null,
          entry: { name: 'UCSF OMOP', privacyTier: 'private' },
          downloading: true,
          onRetry: () => {},
        }}
      />
    );

    expect(screen.getByText(/only private models/i)).toBeInTheDocument();
    expect(screen.queryByText(/always Public/i)).toBeNull();
  });
});

/**
 * Issue #116. The local route is the half that MUST keep its file controls, and
 * these assertions are the reason the marketplace suite's absence-checks are
 * worth anything: the same strings are found here and refused there.
 */
describe('BrxtInstallModal — the local-file route (issue #116)', () => {
  it('keeps drag/drop and the file picker when no origin is given', () => {
    render(<BrxtInstallModal onClose={() => {}} onInstalled={() => {}} />);

    expect(screen.getByText(COPY.addTitle)).toBeInTheDocument();
    // One line, and the zone IS the control: no second "or click to browse" line, no extra
    // "Browse file…" button beside it (Add skill's zone, Knowledge's recipe).
    expect(screen.getByText(COPY.dropZone)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: COPY.dropZoneName })).toBeInTheDocument();
    expect(COPY.dropZoneName).toContain(COPY.dropZone);
    expect(screen.queryByText('or click to browse')).toBeNull();
    expect(screen.queryByRole('button', { name: /Browse file/ })).toBeNull();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Back to marketplace' })).toBeNull();
  });

  /**
   * ⚠ A preloaded path is NOT a marketplace install. Finder hands a
   * double-clicked `.brxt` to the app over IPC and `ExtensionsView` preloads
   * it, so deriving the mode from the path — the obvious shortcut — would strip
   * the file controls off the one route that needs them and leave the user with
   * no way to correct a mis-picked file.
   */
  it('stays on the local route for an IPC-preloaded file, offering to replace it', async () => {
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({ manifest: MANIFEST, skillsPreview: [] })),
    };

    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/playwright.brxt"
      />
    );

    expect(await screen.findByText(COPY.detectedFromBundle)).toBeInTheDocument();
    expect(screen.getByText(COPY.addTitle)).toBeInTheDocument();
    expect(document.querySelector('[data-credit-line]')).toBeNull();
    expect(screen.getByText(COPY.dropZoneAnother)).toBeInTheDocument();
    // The button's name contains the line on screen, whichever line that is (label in name).
    const zone = screen.getByRole('button', { name: COPY.dropZoneAnotherName });
    expect(zone).toHaveAccessibleName(expect.stringContaining(COPY.dropZoneAnother));
  });

  it('labels the local primary action by what it will actually do', async () => {
    const install = vi.fn(async () => ({
      enrolled: true,
      installDir: '/ext/biorouter-playwright',
      manifest: MANIFEST,
    }));
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({ manifest: MANIFEST, skillsPreview: [] })),
      installBrxtBundle: install,
    };

    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/playwright.brxt"
      />
    );

    // Zero env vars: the button installs, so it says so.
    const button = await screen.findByRole('button', { name: 'Install extension' });
    expect(screen.queryByRole('button', { name: /Next: configure/i })).toBeNull();

    await userEvent.setup().click(button);
    await waitFor(() => expect(install).toHaveBeenCalled());
    // The local route records no registry provenance (DR-23): there is none.
    expect(install).toHaveBeenCalledWith(
      '/tmp/playwright.brxt',
      'biorouter-playwright',
      undefined,
      expect.objectContaining({ reviewedManifest: MANIFEST, values: {} })
    );
  });
});

/**
 * The dialog's chrome and its flat sections (spec 3.11): the dialog is the only box, the drop
 * zone is one line and a button, the type roles are the app's, and the tier line (section 13.5)
 * stays on screen as text.
 */
describe('BrxtInstallModal — the dialog', () => {
  const ENV = (overrides: Record<string, unknown>) => ({
    key: 'TOKEN',
    required: true,
    auto_propagate: false,
    description: 'Your API token',
    secret: true,
    ...overrides,
  });

  const withManifest = (env: unknown[]) => {
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({
        manifest: { ...MANIFEST, env_vars: env },
        skillsPreview: [
          { slug: 'pw-skill', name: 'pw-skill', description: 'Drives the browser' },
          { slug: 'pw-two', name: 'pw-two', description: 'Another' },
        ],
      })),
    };
  };

  const open = (props: Partial<React.ComponentProps<typeof BrxtInstallModal>> = {}) =>
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/playwright.brxt"
        {...props}
      />
    );

  it('is a 480px dialog anchored at the top, with Cancel quiet and the tier line in the page', async () => {
    withManifest([]);
    open();
    const dialog = await screen.findByRole('dialog', { name: COPY.addTitle });

    expect(dialog).toHaveAttribute('data-size', 'md');
    expect(dialog).toHaveAttribute('data-anchor', 'top');
    expect(screen.getByRole('button', { name: 'Cancel' }).className).toMatch(/\bbr-fill-rest\b/);
    // §13.5, as text above the Install button, not in a panel and not in help.
    expect(screen.getByText(COPY.tierPublicFile)).toBeVisible();
    expect(dialog.querySelector('.biorouter-modal-panel')).toBeNull();
  });

  it('summarises the bundle flat: facts, the description, and the skills it carries', async () => {
    const user = userEvent.setup({ delay: null });
    withManifest([ENV({})]);
    open();

    expect(await screen.findByText(COPY.detectedFromBundle)).toBeVisible();
    const facts = screen.getByText(/^v0\.1\.0/);
    expect(facts).toHaveTextContent('v0.1.0 · 23 tools · 2 skills · 1 required env var');
    expect(screen.getByText('Browser automation via Playwright.')).toBeVisible();
    // A one-sentence description has nothing to fold.
    expect(screen.queryByRole('button', { name: COPY.readMore })).toBeNull();
    // The skills fold under one line that counts them; each skill and its words are a click away.
    const skills = screen.getByRole('button', { name: COPY.skillsIncluded(2) });
    expect(screen.queryByText('pw-skill')).toBeNull();
    await user.click(skills);
    expect(screen.getByText('pw-skill')).toBeVisible();
    expect(screen.getByText('pw-skill').parentElement).toHaveTextContent(
      'pw-skill: Drives the browser'
    );
  });

  it('shows a long description by its first sentence and folds the rest under Read more', async () => {
    const user = userEvent.setup({ delay: null });
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({
        manifest: {
          ...MANIFEST,
          description:
            'Browser automation via Playwright. It drives Chromium, Firefox and WebKit, e.g. for forms. Needs Node.',
        },
        skillsPreview: [],
      })),
    };
    open();

    expect(await screen.findByText('Browser automation via Playwright.')).toBeVisible();
    expect(screen.queryByText(/drives Chromium/)).toBeNull();
    await user.click(screen.getByRole('button', { name: COPY.readMore }));
    // The rest, whole: "e.g. for" is not a sentence boundary.
    expect(
      screen.getByText('It drives Chromium, Firefox and WebKit, e.g. for forms. Needs Node.')
    ).toBeVisible();
  });

  it('refuses a dropped file it cannot reach, and folds how to install it on that machine', async () => {
    const user = userEvent.setup({ delay: null });
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(),
      getPathForFile: () => '',
    };
    render(<BrxtInstallModal onClose={() => {}} onInstalled={() => {}} />);

    const zone = screen.getByRole('button', { name: COPY.dropZoneName });
    fireEvent.drop(zone, {
      dataTransfer: { files: [new File(['x'], 'playwright.brxt')] },
    });

    // The refusal's reason stays on screen; no debugging chat is offered for it.
    expect(await screen.findByText(COPY.noLocalPath)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Debug with Biorouter' })).toBeNull();
    expect(screen.queryByText(COPY.noLocalPathCommand)).toBeNull();
    await user.click(screen.getByRole('button', { name: COPY.noLocalPathHow }));
    expect(screen.getByText(COPY.noLocalPathSteps)).toBeVisible();
    expect(screen.getByText(COPY.noLocalPathCommand)).toBeVisible();
  });

  it('opens the native picker from the drop zone and reads the file it returns', async () => {
    const user = userEvent.setup({ delay: null });
    const validate = vi.fn(async () => ({ manifest: MANIFEST, skillsPreview: [] }));
    const picker = vi.fn(async () => '/tmp/picked.brxt');
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: validate,
      openBrxtFilePicker: picker,
    };
    render(<BrxtInstallModal onClose={() => {}} onInstalled={() => {}} />);

    await user.click(screen.getByRole('button', { name: COPY.dropZoneName }));

    expect(picker).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(validate).toHaveBeenCalledWith('/tmp/picked.brxt'));
    expect(await screen.findByText(COPY.detectedFromBundle)).toBeInTheDocument();
  });

  /**
   * R-27 (owner message 13): the drop zone is one filled field with a plate, not an outlined box
   * with a bordered tile. jsdom runs no stylesheet, so what it can pin is the contract with the
   * sheet: the one authored class (every colour, edge and state lives in `brxt-install.css`, and
   * `brxtInstallGeometry.browser.test.tsx` measures them), and the `data-state` that sheet keys
   * on. A Tailwind outline utility on the zone is the old recipe coming back.
   */
  it('draws the drop zone as the plated fill, keyed on its state, with no outline utility', async () => {
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => {
        throw new Error('The bundle could not be read');
      }),
      getPathForFile: () => '/tmp/bad.brxt',
    };
    render(<BrxtInstallModal onClose={() => {}} onInstalled={() => {}} />);

    const zone = screen.getByRole('button', { name: COPY.dropZoneName });
    expect(zone.className).toBe('br-brxt-dropzone');
    expect(zone.querySelector('.br-brxt-drop-plate')).not.toBeNull();
    expect(zone.querySelector('.br-brxt-drop-plate')).toHaveAttribute('aria-hidden', 'true');
    expect(zone).not.toHaveAttribute('data-state');

    // A file held over it, then taken away again.
    fireEvent.dragOver(zone);
    expect(zone).toHaveAttribute('data-state', 'dragging');
    fireEvent.dragLeave(zone);
    expect(zone).not.toHaveAttribute('data-state');

    // A bundle that cannot be read leaves the zone in its error state, beside the banner.
    fireEvent.drop(zone, {
      dataTransfer: { files: [new File(['x'], 'bad.brxt')], items: [], types: ['Files'] },
    });
    await waitFor(() => expect(zone).toHaveAttribute('data-state', 'error'));
  });

  /**
   * The shared dialog (`ui/dialog.tsx`, `useReturnFocusToOpener`) decides where first focus goes
   * from the last input the window saw. After a key press it keeps Radix's first stop; after a
   * pointer press, and on a page nobody has touched (a dialog the app raises by itself, such as
   * the one Finder's hand-over opens), it rests on the dialog's own box, which draws no ring. The
   * tracker (`ui/inputTrail`) is module state that every earlier case in this file moved, so a case
   * that depends on the modality sets it itself.
   */
  const keyOpen = () => window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
  const pointerOpen = () => window.dispatchEvent(new Event('pointerdown'));

  function readingFile() {
    const validate = vi.fn(() => new Promise<never>(() => {}));
    const picker = vi.fn(async () => '/tmp/other.brxt');
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: validate,
      openBrxtFilePicker: picker,
    };
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/playwright.brxt"
      />
    );
    return { validate, picker };
  }

  it('keeps the drop zone focusable while it reads a file, so a key open starts on the zone', async () => {
    // Finder hands over a file and the dialog opens already reading it. A disabled drop zone
    // cannot hold focus, which left a key open's first stop on the dialog's own box. The zone
    // answers `aria-disabled` instead, so Radix's first stop is still the zone.
    const user = userEvent.setup({ delay: null });
    keyOpen();
    const { validate, picker } = readingFile();

    const zone = await screen.findByRole('button', { name: COPY.reading });
    expect(zone).not.toBeDisabled();
    expect(zone).toHaveAttribute('aria-disabled', 'true');
    await waitFor(() => expect(zone).toHaveFocus());
    expect(screen.getByRole('dialog')).not.toHaveFocus();

    // It stays on screen without taking a second file while the first is being read.
    await user.click(zone);
    expect(picker).not.toHaveBeenCalled();
    expect(validate).toHaveBeenCalledTimes(1);
  });

  it('rests a pointer open on the dialog box, and one Tab still reaches the reading drop zone', async () => {
    // A pointer open (or an app-raised one) rests on the box, which draws no ring (V4-R5-1). The
    // zone must stay in the tab order while it reads: `aria-disabled`, never `disabled`, which
    // would drop it and leave the first Tab on the Cancel button.
    const user = userEvent.setup({ delay: null });
    pointerOpen();
    readingFile();

    const zone = await screen.findByRole('button', { name: COPY.reading });
    const dialog = screen.getByRole('dialog');
    await waitFor(() => expect(dialog).toHaveFocus());
    expect(zone).not.toHaveFocus();

    await user.tab();
    expect(zone).toHaveFocus();
  });

  it('labels a required variable with a mark that is not spoken, and masks a secret', async () => {
    const user = userEvent.setup({ delay: null });
    withManifest([ENV({ key: 'TEST_KEY' })]);
    open();

    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));

    const field = await screen.findByLabelText(/TEST_KEY/);
    expect(field).toHaveAttribute('type', 'password');
    expect(field).toHaveAttribute('aria-required', 'true');
    // The hint is the manifest's own words, in the empty field.
    expect(field).toHaveAttribute('placeholder', 'Your API token');
    const label = document.querySelector('label[for="brxt-env-TEST_KEY"]') as HTMLElement;
    expect(label).toHaveTextContent('TEST_KEY *');
    expect(label.querySelector('[aria-hidden="true"]')).toHaveTextContent('*');
  });

  it('does not spellcheck a configuration value, secret or not (V4-R7-5)', async () => {
    // An entry is a URL, a path or an id: the red dotted line Chromium draws under one tells a
    // person the correct value is wrong. jsdom has no spellchecker, so the markup is what is read.
    const user = userEvent.setup({ delay: null });
    withManifest([ENV({ key: 'TEST_KEY' }), ENV({ key: 'BASE_URL', secret: false })]);
    open();
    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));

    const entries = [await screen.findByLabelText(/TEST_KEY/), screen.getByLabelText(/BASE_URL/)];
    expect(entries[0]).toHaveAttribute('type', 'password');
    expect(entries[1]).toHaveAttribute('type', 'text');
    for (const entry of entries) {
      expect(entry).toHaveAttribute('spellcheck', 'false');
      expect(entry).toHaveAttribute('autocorrect', 'off');
      expect(entry).toHaveAttribute('autocapitalize', 'off');
    }
  });

  it('says which value is missing when Install is pressed, instead of sitting grey', async () => {
    const user = userEvent.setup({ delay: null });
    const install = vi.fn(async () => ({
      enrolled: true,
      installDir: '/tmp/x',
      manifest: MANIFEST,
    }));
    withManifest([ENV({ key: 'TEST_KEY' })]);
    (window.electron as unknown as { installBrxtBundle: unknown }).installBrxtBundle = install;
    open();
    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));

    const field = await screen.findByLabelText(/TEST_KEY/);
    const installButton = screen.getByRole('button', { name: COPY.installExtension });
    expect(installButton).toBeEnabled();
    expect(screen.queryByText(COPY.valueRequired)).toBeNull();

    await user.click(installButton);

    expect(await screen.findByText(COPY.valueRequired)).toBeVisible();
    expect(field).toHaveAttribute('aria-invalid', 'true');
    expect(field).toHaveAccessibleDescription(COPY.valueRequired);
    await waitFor(() => expect(field).toHaveFocus());
    expect(install).not.toHaveBeenCalled();

    // The message follows what is typed.
    await user.type(field, 'abc');
    expect(screen.queryByText(COPY.valueRequired)).toBeNull();
  });

  it('keeps optional variables behind a disclosure when some are required', async () => {
    const user = userEvent.setup({ delay: null });
    withManifest([ENV({}), ENV({ key: 'OPTIONAL_KEY', required: false, secret: false })]);
    open();
    await user.click(await screen.findByRole('button', { name: 'Next: configure' }));

    expect(screen.queryByLabelText('OPTIONAL_KEY')).toBeNull();
    const toggle = screen.getByRole('button', { name: COPY.optionalVariables(1) });
    expect(toggle).toHaveAccessibleDescription(COPY.prefilled);
    await user.click(toggle);
    expect(await screen.findByLabelText('OPTIONAL_KEY')).toBeInTheDocument();
  });

  it('shows optional-only settings open, with the reassurance as help on their title', async () => {
    const user = userEvent.setup({ delay: null });
    withManifest([ENV({ key: 'HEADLESS', required: false, secret: false, default: 'true' })]);
    open();
    await user.click(await screen.findByRole('button', { name: 'Next: optional settings' }));

    expect(await screen.findByLabelText('HEADLESS')).toBeVisible();
    expect(screen.getByRole('heading', { name: COPY.optionalSettings })).toBeVisible();
    const help = screen.getByRole('button', { name: `About ${COPY.optionalSettings}` });
    expect(help).toHaveAccessibleDescription(COPY.optionalHelp('Playwright Agent', 1));
    // Nothing is required, so Install is reachable at once, and no paragraph carries the help.
    expect(screen.getByRole('button', { name: COPY.installExtension })).toBeEnabled();
    expect(screen.queryByText(/pre-filled with defaults — install/)).toBeNull();
  });

  it('names the publisher and version under the title, and says "from the marketplace" once', async () => {
    withManifest([]);
    open({
      preloadedFilePath: '/tmp/cdw.brxt',
      origin: {
        kind: 'marketplace',
        registrySource: { registryId: 'cdwagent' },
        credit: null,
        entry: { name: 'CDWAgent', organization: 'BaranziniLab · UCSF', privacyTier: 'private' },
        downloading: false,
        onRetry: () => {},
      },
    });

    const dialog = await screen.findByRole('dialog', {
      name: COPY.installTitle('Playwright Agent'),
    });
    expect(dialog).toHaveAccessibleDescription('BaranziniLab · UCSF · v0.1.0');
    // Only the listing's display name matches CDW. The manifest names a different extension.
    expect(screen.getByTestId('privacy-badge')).toHaveTextContent('Private · unverified');
    expect(screen.queryByText(/only private models/i)).toBeNull();
    // The summary's first line is the one statement of where it came from.
    expect(await screen.findAllByText(COPY.fromMarketplace)).toHaveLength(1);
  });

  it('says what it is waiting for in one status line with the shared spinner', () => {
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        origin={{
          kind: 'marketplace',
          registrySource: { registryId: 'playwright-agent' },
          credit: null,
          entry: { name: 'Playwright Agent' },
          downloading: true,
          onRetry: () => {},
        }}
      />
    );

    const status = screen.getByRole('status');
    expect(status).toHaveTextContent(COPY.downloading('Playwright Agent'));
    expect(status.querySelector('.br-spinner')).not.toBeNull();
    expect(document.querySelector('.animate-pulse')).toBeNull();
  });

  it('has no dash in a sentence it says', () => {
    const sentences = [
      COPY.tierPrivate,
      COPY.tierUnconfirmed,
      COPY.tierPrivateOff,
      COPY.tierPublicMarketplace,
      COPY.tierPublicFile,
      COPY.noLocalPath,
      COPY.noLocalPathHow,
      COPY.noLocalPathSteps,
      COPY.registerFailed,
      COPY.optionalHelp('X', 3),
    ];
    for (const text of sentences) expect(text).not.toMatch(/[\u2013\u2014]/);
  });
});

/**
 * The gptr rename. A bundle whose manifest still says an old id (`gptragent.brxt`, which BAAM
 * serves until old clients are rare) installs under the id the extension has now, so the folder,
 * the provenance record and the config entry all say `gptr` and its tools are `gptr__*`. The
 * entry point stays the bundle's own: it is the script the bundle really ships. A bundle that was
 * never renamed keeps the name it declares exactly, case included.
 */
describe('BrxtInstallModal: a bundle under a renamed id', () => {
  const bundle = (manifest: Partial<BrxtManifest>, enrolled = true) => {
    const shown = { ...MANIFEST, ...manifest, env_vars: [] };
    const install = vi.fn(async (_path: string, name: string) => ({
      installDir: `/ext/${name}`,
      enrolled,
      manifest: shown,
    }));
    (window as unknown as { electron: unknown }).electron = {
      validateBrxtBundle: vi.fn(async () => ({ manifest: shown, skillsPreview: [] })),
      installBrxtBundle: install,
    };
    return install;
  };

  it('keeps the dialog open when the selected daemon did not enroll the package', async () => {
    bundle({ name: 'CDWAgent', entry_point: 'cdwagent' }, false);
    const closed = vi.fn();
    render(
      <BrxtInstallModal
        onClose={closed}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/cdwagent.brxt"
      />
    );
    await userEvent.setup().click(await screen.findByRole('button', { name: 'Install extension' }));
    expect(await screen.findByText(COPY.registerFailed)).toBeVisible();
    expect(closed).not.toHaveBeenCalled();
    expect(getExtensions).not.toHaveBeenCalled();
  });

  it('installs gptragent.brxt as gptr, keeping the entry point it ships', async () => {
    const install = bundle({
      name: 'gptragent',
      display_name: 'gptr Agent',
      entry_point: 'gptragent',
      repository: 'https://github.com/Broccolito/gptr',
    });
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/gptragent.brxt"
        origin={{
          kind: 'marketplace',
          registrySource: {
            registryId: 'gptragent',
            sourceUrl: 'https://example.test/gptragent.brxt',
          },
          credit: null,
          entry: { name: 'gptr Agent', privacyTier: 'public' },
          downloading: false,
          onRetry: () => {},
        }}
      />
    );

    await userEvent.setup().click(await screen.findByRole('button', { name: 'Install extension' }));

    await waitFor(() => expect(getExtensions).toHaveBeenCalledWith(true));
    expect(install).toHaveBeenCalledWith(
      '/tmp/gptragent.brxt',
      'gptr',
      {
        registryId: 'gptragent',
        sourceUrl: 'https://example.test/gptragent.brxt',
      },
      expect.objectContaining({
        reviewedManifest: expect.objectContaining({ name: 'gptragent', entry_point: 'gptragent' }),
        values: {},
      })
    );
  });

  it('keeps the name a bundle that was never renamed declares, case included', async () => {
    const install = bundle({
      name: 'BiorOffice',
      display_name: 'BiorOffice',
      entry_point: 'bioroffice',
    });
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/bioroffice.brxt"
      />
    );

    await userEvent.setup().click(await screen.findByRole('button', { name: 'Install extension' }));

    await waitFor(() => expect(getExtensions).toHaveBeenCalledWith(true));
    expect(install).toHaveBeenCalledWith(
      '/tmp/bioroffice.brxt',
      'BiorOffice',
      undefined,
      expect.objectContaining({
        reviewedManifest: expect.objectContaining({
          name: 'BiorOffice',
          entry_point: 'bioroffice',
        }),
      })
    );
  });
});

it('shows a mismatched marketplace identity before configuration or installation', async () => {
  const install = vi.fn();
  vi.stubGlobal('electron', {
    ...window.electron,
    validateBrxtBundle: async () => ({
      manifest: {
        name: 'fixture-library',
        display_name: 'Library',
        description: '',
        version: '1.0.0',
        entry_point: 'notes',
        env_vars: [],
      },
      skillsPreview: [],
    }),
    installBrxtBundle: install,
  });
  try {
    render(
      <BrxtInstallModal
        onClose={() => {}}
        onInstalled={() => {}}
        preloadedFilePath="/tmp/notes.brxt"
        origin={{
          kind: 'marketplace',
          registrySource: { registryId: 'fixture-notes', expectedExtension: 'fixture-notes' },
          credit: null,
          entry: { name: 'Notes' },
          downloading: false,
          onRetry: () => {},
        }}
      />
    );
    expect(
      await screen.findByText(/selected "fixture-notes".*declares "fixture-library"/)
    ).toBeTruthy();
    expect(install).not.toHaveBeenCalled();
  } finally {
    vi.unstubAllGlobals();
  }
});

/**
 * OP-P0-11. A bundle that ships no `uv.lock` is installed with packages resolved
 * during install, and the daemon reports `dependenciesUnpinned`. The person who
 * pressed Install is told so in the same notice that says it installed; a bundle
 * that ships its lock gets the plain notice.
 */
describe('BrxtInstallModal: a bundle without a lock file', () => {
  for (const [unpinned, expected] of [
    [true, `${COPY.installedToast}. ${COPY.unpinnedNote}`],
    [false, COPY.installedToast],
  ] as const) {
    it(`says ${unpinned ? 'the packages were resolved during install' : 'only that it installed'}`, async () => {
      const toastSuccess = vi.spyOn(toastService, 'success').mockImplementation(() => undefined);
      (window as unknown as { electron: unknown }).electron = {
        validateBrxtBundle: vi.fn(async () => ({ manifest: MANIFEST, skillsPreview: [] })),
        installBrxtBundle: vi.fn(async () => ({
          success: true,
          enrolled: true,
          enabled: true,
          installDir: '/ext/playwrightagent',
          manifest: MANIFEST,
          ...(unpinned ? { dependenciesUnpinned: true } : {}),
        })),
      };
      render(
        <BrxtInstallModal
          onClose={() => {}}
          onInstalled={() => {}}
          preloadedFilePath="/tmp/playwright.brxt"
        />
      );

      await userEvent
        .setup()
        .click(await screen.findByRole('button', { name: 'Install extension' }));

      await waitFor(() => expect(toastSuccess).toHaveBeenCalled());
      expect(toastSuccess).toHaveBeenCalledWith({
        title: MANIFEST.display_name,
        msg: expected,
      });
      toastSuccess.mockRestore();
    });
  }
});
