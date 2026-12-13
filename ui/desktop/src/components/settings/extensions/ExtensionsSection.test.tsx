import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
  extensionsList: [] as Array<Record<string, unknown>>,
  addExtension: vi.fn(async () => undefined),
  removeExtension: vi.fn(async () => undefined),
  getExtensions: vi.fn(async () => []),
  toggleExtensionDefault: vi.fn(async () => undefined),
  activateExtensionDefault: vi.fn(async () => undefined),
  deleteExtension: vi.fn(
    async (_args: {
      name: string;
      removeFromConfig: (id: string) => Promise<void>;
    }): Promise<void> => undefined
  ),
  success: vi.fn(),
  error: vi.fn(),
}));

// `useConfig` THROWS outside a ConfigProvider (`ConfigContext.tsx`, the
// `throw new Error('useConfig must be used within a ConfigProvider')`) and the
// context object itself is module-private (`const ConfigContext =
// createContext<ConfigContextType | undefined>(undefined);`, no `export`), so it
// cannot be wrapped — the component must be given a mocked hook. Same shape as
// the sibling `capabilities/CapabilitiesSection.test.tsx`.
// The credit lines have their own suite (`baam/creditSurfaces.test.tsx`); here they stay
// absent, so this spec sees what it saw before them and asks the daemon nothing.
vi.mock('../../baam/credits', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../baam/credits')>()),
  useMarketplaceCredits: () => null,
}));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: mocks.extensionsList,
    addExtension: mocks.addExtension,
    removeExtension: mocks.removeExtension,
    getExtensions: mocks.getExtensions,
    // The default provider is read on mount; no provider here, so the cards judge nothing.
    read: vi.fn(async () => null),
    getProviders: vi.fn(async () => []),
  }),
  // Every card now carries a `PrivacyBadge` (issue #56 §13.5), and the badge
  // reads the master switch off this same context. It throws rather than
  // defaulting when a mock omits this — see the warning in `ui/PrivacyBadge.tsx`,
  // which is the deliberate trade against a prop nine call sites would have to
  // remember to pass.
  usePrivacyTiersEnabled: () => true,
}));

// `./index` re-exports the real extension-manager calls, which would hit the daemon.
vi.mock('./index', () => ({
  toggleExtensionDefault: mocks.toggleExtensionDefault,
  activateExtensionDefault: mocks.activateExtensionDefault,
  deleteExtension: mocks.deleteExtension,
}));

vi.mock('../../../toasts', () => ({
  toastService: { success: mocks.success, error: mocks.error },
}));

// DEFAULT export — `ExtensionsSection.tsx` is `export default function
// ExtensionsSection(...)`; there is no named export, so `import { ExtensionsSection }`
// is `undefined` and React throws "type is invalid" at render.
import ExtensionsSection from './ExtensionsSection';

// `ExtensionItem` names its Radix switch by the row's title (`aria-labelledby`), and
// `getFriendlyTitle` for a `platform` entry named `Workspace` is 'Workspace Control' (the
// platform names in `extensionDisplayName.ts` state it), the name the daemon and the
// Capabilities list use. The section never renders that row, which the tests below pin.

/**
 * ⚠ These fixtures use the names the DAEMON sends, not the config keys.
 * `PlatformExtensionDef.name` is the extension's `EXTENSION_NAME` constant —
 * `"Workspace"` and `"Chat Recall"` (`crates/biorouter/src/agents/extension.rs`
 * + `workspace_extension.rs:44` / `chatrecall_extension.rs:14`) — which is what
 * `useConfig().extensionsList` carries. Verified off the live React props in
 * the dev GUI during Task 31's pass.
 *
 * They used to read `'workspace'` / `'chatrecall'`, and that is exactly why the
 * whole of decision 14 shipped inert: this suite was green while a real click
 * on the real switch suggested nothing, because neither the `name === 'workspace'`
 * arm nor the `find(e => e.name === 'chatrecall')` lookup could ever match.
 */
const workspaceEntry = (enabled: boolean) => ({
  type: 'platform',
  name: 'Workspace',
  description: 'Workspace Control',
  enabled,
});
const chatrecallEntry = (enabled: boolean) => ({
  type: 'platform',
  name: 'Chat Recall',
  description: 'Recall chats',
  enabled,
});

/**
 * ⚠ **The chatrecall-suggestion suite was retired here, not weakened** (#76).
 *
 * Decision 14's prompt fired when the user turned Workspace Control ON **from
 * the Extensions tab**. Workspace is now a built-in capability: it is filtered
 * out of this surface entirely (`ExtensionsSection.tsx` drops anything
 * `isCapabilityExtension`), and it ships enabled. So the trigger this suite
 * drove — `findByRole('switch', { name: 'Toggle Workspace extension' })` —
 * cannot exist here, and every test in it was asserting against a control that
 * no longer renders.
 *
 * What replaces it is the assertion that matters now: Workspace must NOT appear
 * on this screen. That is the actual requirement, and it is the one that would
 * regress if someone removed the capability key.
 *
 * ⚠ The suggestion itself still needs a home. Its toast lives in
 * `ExtensionsSection.tsx` on a branch that is now unreachable, and re-homing it
 * on the Capabilities toggle is tracked on #76 — it is a product question
 * (a default-on capability arguably has nothing to suggest at enable time)
 * rather than a mechanical move, so it is not being decided by a test edit.
 */
describe('ExtensionsSection — Workspace is a capability, not an extension', () => {
  it('does not render Workspace among the toggleable extensions', async () => {
    mocks.extensionsList = [workspaceEntry(true), chatrecallEntry(false)];
    render(<ExtensionsSection />);

    // The switch is named by the row's title now, so the query names the row. (`/Toggle
    // Workspace/` would pass vacuously: nothing is called that any more.)
    await waitFor(() =>
      expect(screen.queryByRole('switch', { name: /Workspace/i })).not.toBeInTheDocument()
    );
    // Neither the bare name nor the one the resolver gives it: the row's absence must not
    // depend on which spelling a future title uses.
    expect(screen.queryByText('Workspace')).not.toBeInTheDocument();
    expect(screen.queryByText('Workspace Control')).not.toBeInTheDocument();
  });
});

/**
 * Crew is a capability too: it ships with Biorouter (`PLATFORM_EXTENSIONS["crew"]` in
 * `crates/biorouter/src/agents/extension.rs`), and its switch is in Settings → Chat →
 * Capabilities. The daemon lists it as `{ type: 'platform', name: 'crew' }`.
 */
describe('ExtensionsSection — Crew is a capability, not an extension', () => {
  it('does not render Crew among the extensions, on or off', async () => {
    mocks.extensionsList = [
      { type: 'platform', name: 'crew', description: 'Crew', bundled: true, enabled: false },
      {
        type: 'stdio',
        name: 'medcp',
        description: 'Local clinical MCP',
        cmd: 'node',
        args: ['server.js'],
        enabled: true,
      },
    ];
    render(<ExtensionsSection />);

    await screen.findByText('Local clinical MCP');
    expect(screen.queryByRole('switch', { name: /crew/i })).not.toBeInTheDocument();
    expect(screen.queryByText(/^crew$/i)).not.toBeInTheDocument();
  });
});

/** Model setup's key is a word an extension may be named, and a person's own keeps its place. */
describe('ExtensionsSection with an extension of the person’s own named models', () => {
  it('is listed with the rest, and Model setup is not', async () => {
    mocks.extensionsList = [
      {
        type: 'stdio',
        name: 'models',
        description: 'Their own model catalog',
        cmd: 'node',
        args: ['server.js'],
        enabled: true,
      },
    ];
    const { unmount } = render(<ExtensionsSection />);
    expect(await screen.findByText('Their own model catalog')).toBeInTheDocument();
    unmount();

    mocks.extensionsList = [
      {
        type: 'platform',
        name: 'models',
        description: 'Model setup of Biorouter',
        bundled: true,
        enabled: true,
      },
      {
        type: 'stdio',
        name: 'medcp',
        description: 'Local clinical MCP',
        cmd: 'node',
        args: ['server.js'],
        enabled: true,
      },
    ];
    render(<ExtensionsSection />);
    await screen.findByText('Local clinical MCP');
    expect(screen.queryByText('Model setup of Biorouter')).not.toBeInTheDocument();
  });
});

const customEntry = {
  type: 'stdio',
  name: 'medcp',
  description: 'Local clinical MCP',
  cmd: 'node',
  args: ['server.js'],
  enabled: true,
};

describe('ExtensionsSection — the groups and the row menu', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.extensionsList = [customEntry];
  });

  it.each([
    ['/sandbox/config/extensions/medcp', 'medcp', 'medcp'],
    ['C:\\sandbox\\config\\extensions\\medcp', 'medcp', 'medcp'],
    ['/sandbox/config/extensions/GptrAgent', 'gptr', 'gptragent'],
  ])('removes the installed uv package once from Settings (%s)', async (dir, name, selector) => {
    const uninstall = vi.fn().mockResolvedValue({ success: true });
    vi.stubGlobal('electron', { ...window.electron, uninstallBrxtExtension: uninstall });
    try {
      mocks.extensionsList = [
        {
          ...customEntry,
          name,
          removalId: selector,
          cmd: 'uv',
          args: ['run', '--directory', dir, name],
        },
      ];
      mocks.deleteExtension.mockImplementationOnce(async ({ name, removeFromConfig }) =>
        removeFromConfig(name)
      );
      const user = userEvent.setup({ delay: null });
      render(<ExtensionsSection />);
      await user.click(await screen.findByRole('button', { name: /More actions for / }));
      await user.click(await screen.findByRole('menuitem', { name: 'Remove…' }));
      const dialog = await screen.findByRole('dialog', { name: `Remove "${name}"?` });
      await user.click(within(dialog).getByRole('button', { name: 'Confirm removal' }));
      await waitFor(() => expect(uninstall).toHaveBeenCalledWith(selector));
      expect(uninstall).toHaveBeenCalledTimes(1);
      expect(mocks.removeExtension).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('labels the groups in the caps style with a count and no dot', async () => {
    mocks.extensionsList = [customEntry, { ...customEntry, name: 'zzz', enabled: false }];
    render(<ExtensionsSection />);

    const enabled = await screen.findByRole('heading', { level: 2, name: /^Enabled 1$/ });
    expect(enabled).toHaveClass('text-caps');
    expect(screen.getByRole('heading', { level: 2, name: /^Available 1$/ })).toBeInTheDocument();
    // The status dots were a second way of saying what the switch already says.
    expect(document.querySelector('h2 > span.rounded-full')).toBeNull();
    // And it is not the old title-cased wording.
    expect(screen.queryByText(/Default Extensions/)).toBeNull();
  });

  it('says what a filter found nothing for, rather than leaving the page blank', async () => {
    render(<ExtensionsSection searchTerm="no-such-extension" />);

    expect(await screen.findByText('No matching extensions')).toBeInTheDocument();
    expect(screen.queryByText('No extensions yet')).toBeNull();
  });

  it('opens the configure dialog from Configure… and the removal question from Remove…', async () => {
    const user = userEvent.setup({ delay: null });
    render(<ExtensionsSection />);

    await user.click(await screen.findByRole('button', { name: 'More actions for Medcp' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Configure…' }));
    expect(await screen.findByRole('dialog', { name: 'Update extension' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    await user.click(screen.getByRole('button', { name: 'More actions for Medcp' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Remove…' }));
    // The dialog starts on the question, not on the form the person did not ask for.
    expect(await screen.findByRole('dialog', { name: 'Remove "medcp"?' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Confirm removal' })).toBeInTheDocument();
    // Cancel closes it, since there was no form to go back to.
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('gives focus back to the row’s ⋯ button when the dialog closes, whichever way it closes', async () => {
    // The menu item that opened the dialog is gone by then, so without this a keyboard user is
    // left on the page and begins again at the top of the list.
    const user = userEvent.setup({ delay: null });
    render(<ExtensionsSection />);

    const more = await screen.findByRole('button', { name: 'More actions for Medcp' });
    await user.click(more);
    await user.click(await screen.findByRole('menuitem', { name: 'Configure…' }));
    await screen.findByRole('dialog', { name: 'Update extension' });
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'More actions for Medcp' })).toHaveFocus()
    );

    await user.click(screen.getByRole('button', { name: 'More actions for Medcp' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Remove…' }));
    await screen.findByRole('dialog', { name: 'Remove "medcp"?' });
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'More actions for Medcp' })).toHaveFocus()
    );
  });
});

describe('ExtensionsSection: renaming an extension in the configure dialog', () => {
  const REFUSAL =
    '"crew" is a name Biorouter uses for its own Crew capability, so choose another name for this extension.';

  beforeEach(() => {
    vi.clearAllMocks();
    // With its timeout, as the daemon lists it: the dialog will not save without one.
    mocks.extensionsList = [{ ...customEntry, timeout: 300 }];
  });

  /** Open Configure… on the one row, replace its name with `name`, and save. */
  async function rename(name: string) {
    const user = userEvent.setup({ delay: null });
    render(<ExtensionsSection />);
    await user.click(await screen.findByRole('button', { name: 'More actions for Medcp' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Configure…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Update extension' });
    const field = within(dialog).getByLabelText('Name');
    await user.clear(field);
    await user.type(field, name);
    await user.click(within(dialog).getByTestId('extension-submit-btn'));
    return dialog;
  }

  it('keeps the original and the dialog open when the daemon refuses the new name', async () => {
    // The generated client throws the response body, and the route's refusal is plain text.
    mocks.addExtension.mockRejectedValueOnce(REFUSAL);

    const dialog = await rename('crew');

    const shown = await within(dialog).findByTestId('extension-submit-error');
    expect(shown).toHaveTextContent(REFUSAL);
    expect(shown).toHaveAttribute('role', 'alert');
    expect(mocks.addExtension).toHaveBeenCalledTimes(1);
    expect((mocks.addExtension.mock.calls[0] as unknown[])[0]).toBe('crew');
    // The old name was never removed: the refused write cost the person nothing.
    expect(mocks.removeExtension).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog', { name: 'Update extension' })).toBe(dialog);
    expect(within(dialog).getByLabelText('Name')).toHaveValue('crew');
    expect(within(dialog).getByTestId('extension-submit-btn')).toBeEnabled();
    expect(mocks.error).not.toHaveBeenCalled();
  });

  it('writes the new name first and removes the old one only after it was accepted', async () => {
    await rename('lab-medcp');

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(mocks.addExtension).toHaveBeenCalledTimes(1);
    expect((mocks.addExtension.mock.calls[0] as unknown[])[0]).toBe('lab-medcp');
    expect(mocks.removeExtension).toHaveBeenCalledTimes(1);
    expect(mocks.removeExtension).toHaveBeenCalledWith('medcp');
    expect(mocks.addExtension.mock.invocationCallOrder[0]).toBeLessThan(
      mocks.removeExtension.mock.invocationCallOrder[0]
    );
  });

  it('never removes the entry it just wrote when the new name is the same id', async () => {
    // `MED CP` and `medcp` reduce to one stored key, so the write replaced it in place.
    await rename('MED CP');

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(mocks.addExtension).toHaveBeenCalledTimes(1);
    expect((mocks.addExtension.mock.calls[0] as unknown[])[0]).toBe('MED CP');
    expect(mocks.removeExtension).not.toHaveBeenCalled();
  });
});
