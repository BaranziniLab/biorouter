/**
 * Add custom extension, against the daemon's refusal of a name Biorouter keeps for one of its own
 * capabilities (preview 1's finding: `crew` was answered "Extension added and enabled", kept in
 * `config.yaml`, and dropped by the next read, so it never loaded).
 *
 * The real `activateExtensionDefault` runs here, so what is asserted is the whole path from the
 * route's answer to the dialog: the generated client throws the 400's plain text body as a
 * string, and the dialog shows that sentence and stays open, with no success toast.
 */
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { EXTENSIONS_COPY } from './copy';
import { EXTENSION_MODAL_COPY } from '../settings/extensions/copy';
import { toastService } from '../../toasts';

const REFUSAL =
  '"crew" is a name Biorouter uses for its own Crew capability, so choose another name for this extension.';

const mocks = vi.hoisted(() => ({
  addExtension: vi.fn<(...args: unknown[]) => Promise<void>>(async () => undefined),
  removeExtension: vi.fn(async () => undefined),
  getExtensions: vi.fn(async () => []),
  read: vi.fn(async () => null),
  getProviders: vi.fn(async () => []),
}));

vi.mock('../baam/credits', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../baam/credits')>()),
  useMarketplaceCredits: () => null,
}));

vi.mock('../ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: [],
    addExtension: mocks.addExtension,
    removeExtension: mocks.removeExtension,
    getExtensions: mocks.getExtensions,
    read: mocks.read,
    getProviders: mocks.getProviders,
  }),
  usePrivacyTiersEnabled: () => true,
  useExtensionsListIfProvided: () => [],
}));

vi.mock('../ui/scroll-area', () => ({
  ScrollArea: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));

// Nothing here may reach a credential store or ask for a person's proof.
vi.mock('../../utils/userAction', () => ({ userActionHeaders: async () => ({}) }));

import ExtensionsView from './ExtensionsView';

describe('Add custom extension against a reserved name', () => {
  let success: ReturnType<typeof vi.spyOn>;
  let error: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    mocks.addExtension.mockReset();
    success = vi.spyOn(toastService, 'success').mockImplementation(() => undefined);
    error = vi.spyOn(toastService, 'error').mockImplementation(() => undefined);
    Object.defineProperty(window, 'electron', {
      configurable: true,
      value: { platform: 'linux', on: vi.fn(() => vi.fn()) },
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    Reflect.deleteProperty(window, 'electron');
  });

  /** Open the dialog from the band's Add menu and submit a command extension called `name`. */
  async function addCustom(name: string) {
    const user = userEvent.setup({ delay: null });
    render(
      <MemoryRouter>
        <ExtensionsView onClose={vi.fn()} setView={vi.fn()} viewOptions={{}} />
      </MemoryRouter>
    );
    await user.click(await screen.findByRole('button', { name: EXTENSIONS_COPY.add }));
    await user.click(screen.getByRole('menuitem', { name: EXTENSIONS_COPY.custom }));
    const dialog = await screen.findByRole('dialog', { name: EXTENSIONS_COPY.customTitle });
    await user.type(within(dialog).getByLabelText(EXTENSION_MODAL_COPY.nameLabel), name);
    await user.type(
      within(dialog).getByLabelText(EXTENSION_MODAL_COPY.commandLabel),
      'npx -y lab-server'
    );
    await user.click(within(dialog).getByTestId('extension-submit-btn'));
    return dialog;
  }

  it('shows the daemon’s sentence, stays open and never says the extension was added', async () => {
    // The generated client throws the response body, and the route's refusal is plain text.
    mocks.addExtension.mockRejectedValue(REFUSAL);

    const dialog = await addCustom('crew');

    const shown = await within(dialog).findByTestId('extension-submit-error');
    expect(shown).toHaveTextContent(REFUSAL);
    expect(shown).toHaveAttribute('role', 'alert');
    expect(mocks.addExtension).toHaveBeenCalledTimes(1);
    expect(mocks.addExtension.mock.calls[0][0]).toBe('crew');
    // Still open, with what was typed, so the person changes the name and nothing else.
    expect(screen.getByRole('dialog', { name: EXTENSIONS_COPY.customTitle })).toBe(dialog);
    expect(within(dialog).getByLabelText(EXTENSION_MODAL_COPY.nameLabel)).toHaveValue('crew');
    expect(within(dialog).getByTestId('extension-submit-btn')).toBeEnabled();
    expect(success).not.toHaveBeenCalled();
    // The sentence is the whole answer: no second, vaguer toast beside it.
    expect(error).not.toHaveBeenCalled();
    expect(screen.queryByText(EXTENSION_MODAL_COPY.saveFailed)).toBeNull();
  });

  it('still closes on a write the daemon accepted, with the success toast', async () => {
    mocks.addExtension.mockResolvedValue(undefined);

    await addCustom('lab-crew');

    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: EXTENSIONS_COPY.customTitle })).toBeNull()
    );
    expect(success).toHaveBeenCalledWith({
      title: 'lab-crew',
      msg: 'Extension added and enabled',
    });
    expect(error).not.toHaveBeenCalled();
  });

  it('closes on any other failure with the error toast, as it always did', async () => {
    // A bare 500 arrives as an empty object.
    mocks.addExtension.mockRejectedValue({});
    vi.spyOn(console, 'error').mockImplementation(() => undefined);

    await addCustom('lab-tools');

    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: EXTENSIONS_COPY.customTitle })).toBeNull()
    );
    expect(error).toHaveBeenCalledWith({ title: 'lab-tools', msg: 'Failed to add extension' });
    expect(success).not.toHaveBeenCalled();
  });
});
