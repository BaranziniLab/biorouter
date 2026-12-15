import { render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import PrivacyPanel from './PrivacyPanel';
import { __resetDisclosureStoreForTests } from '../../privacy/disclosureCopy';

const mocks = vi.hoisted(() => ({
  read: vi.fn(async () => undefined as unknown),
  getProviders: vi.fn(),
  getPrivacyDisclosure: vi.fn(),
  ackPrivacyDisclosure: vi.fn(),
  model: { currentModel: 'gpt-5.5-2026-04-24', currentProvider: 'versa_azure' } as {
    currentModel: string | null;
    currentProvider: string | null;
    modelConfigStatus?: 'loading' | 'ready';
  } | null,
}));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ read: mocks.read, upsert: vi.fn(), getProviders: mocks.getProviders }),
}));
vi.mock('../../ModelAndProviderContext', () => ({
  useOptionalModelAndProvider: () => mocks.model ?? undefined,
  useModelAndProvider: () => mocks.model,
}));
// Fixtures, not the product's sentences: the one definition lives in Rust.
vi.mock('../../../api', () => ({
  getPrivacyDisclosure: mocks.getPrivacyDisclosure,
  ackPrivacyDisclosure: mocks.ackPrivacyDisclosure,
}));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));

const served = {
  title_template: '{provider} is not hosted by your institution.',
  long: 'DIALOG-COPY-MARKER about this model and this chat.',
  short: 'SHORT-MARKER',
  settings_title: 'SETTINGS-TITLE-MARKER',
  settings: 'SETTINGS-COPY-MARKER about such models.',
  acknowledged: true,
};

beforeEach(() => {
  vi.clearAllMocks();
  __resetDisclosureStoreForTests();
  mocks.model = { currentModel: 'gpt-5.5-2026-04-24', currentProvider: 'versa_azure' };
  mocks.getPrivacyDisclosure.mockResolvedValue({ data: served });
  mocks.getProviders.mockResolvedValue([
    { name: 'versa_azure', resolved_tier: 'private', metadata: { tier: 'private' } },
    { name: 'claude_code', resolved_tier: 'public', metadata: { tier: 'public' } },
  ]);
});

/** The statement as the model row's help mark announces it, open or not. */
const findStatement = async () => {
  const mark = await screen.findByRole('button', { name: 'About Current model' });
  return document.getElementById(mark.getAttribute('aria-describedby')!)!;
};
/** The row's one line, as a person reads it: the label and the value, never the folded words. */
const modelRow = () => {
  const row = screen.getByTestId('privacy-current-model').cloneNode(true) as HTMLElement;
  row.querySelectorAll('.sr-only').forEach((node) => node.remove());
  return row;
};

// W2-PRV-14: the panel led with the dialog's copy ("Anything a chat on this
// model can reach", "switch this chat"), and a person on a private model read
// "this model" as their own.
describe('PrivacyPanel’s statement about non-private models', () => {
  it('leads with the served class-level copy, not the dialog’s', async () => {
    render(<PrivacyPanel />);
    const statement = await findStatement();
    expect(statement).toHaveTextContent('SETTINGS-TITLE-MARKER');
    expect(statement).toHaveTextContent('SETTINGS-COPY-MARKER');
    expect(statement).not.toHaveTextContent('DIALOG-COPY-MARKER');
    // Still above the switch (DR-17 requirement 3).
    const row = screen.getByRole('switch', { name: /Privacy tiers/ }).closest('div');
    expect(statement.compareDocumentPosition(row!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('says which side of the line the current model is on', async () => {
    render(<PrivacyPanel />);
    await waitFor(() => expect(modelRow().textContent).toBe('Current modelGPT-5.5 · Private'));
  });

  it('says public for a public model, and nothing while the tier is unresolved', async () => {
    mocks.model = { currentModel: 'claude-fable-5-1', currentProvider: 'claude_code' };
    const { unmount } = render(<PrivacyPanel />);
    await waitFor(() =>
      expect(modelRow().textContent).toBe('Current modelClaude Fable 5.1 · Public')
    );
    // Public is a fact at a glance, in the page's own ink: not a warning, and not muted away.
    const tier = within(screen.getByTestId('privacy-current-model')).getByText('Public');
    expect(tier).toHaveClass('text-text-default');
    expect(tier).toBeVisible();
    unmount();

    mocks.getProviders.mockRejectedValue(new Error('catalog down'));
    render(<PrivacyPanel />);
    await findStatement();
    await waitFor(() => expect(mocks.getProviders).toHaveBeenCalled());
    // The name alone: an unresolved tier is never stated as public, or as private.
    expect(modelRow().textContent).toBe('Current modelClaude Fable 5.1');
  });

  it('says no model is set only once the configuration has been read', async () => {
    mocks.model = { currentModel: null, currentProvider: null, modelConfigStatus: 'loading' };
    const { rerender } = render(<PrivacyPanel />);
    await findStatement();
    expect(modelRow().textContent).toBe('Current model');
    mocks.model = { currentModel: null, currentProvider: null, modelConfigStatus: 'ready' };
    rerender(<PrivacyPanel />);
    expect(modelRow().textContent).toBe('Current modelNot set');
  });

  it('falls back to the dialog’s copy from a daemon that serves no settings copy', async () => {
    mocks.getPrivacyDisclosure.mockResolvedValue({
      data: { ...served, settings: undefined, settings_title: undefined },
    });
    render(<PrivacyPanel />);
    const statement = await findStatement();
    expect(statement).toHaveTextContent('DIALOG-COPY-MARKER');
    expect(statement).toHaveTextContent('A non-private model is not hosted by your institution.');
  });
});
