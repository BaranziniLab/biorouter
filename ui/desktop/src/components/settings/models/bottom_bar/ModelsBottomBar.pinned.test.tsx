import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import ModelsBottomBar, {
  CHAT_KEEPS_ITS_MODEL_NOTE,
  NEW_CHATS_MODEL_HEADING,
  NEW_CHATS_MODEL_NOTE,
} from './ModelsBottomBar';
import { __resetDisclosureStoreForTests } from '../../../privacy/disclosureCopy';
import { PendingChatModelContext } from '../pendingChatModel';
import { MODEL_COPY } from '../../../bottom_menu/copy';

/**
 * Issue #56 / F2 — the chip states what runs in THIS chat.
 *
 * The measured defect: Settings' Models tab, as it was then, → Claude Code / claude-opus-5, then
 * send into a chat whose `privacy_tier` is `private`. The turn was served by
 * Versa — `restore_provider_from_session` binds the session row's own provider
 * — while this chip read `claude-opus-5`, the model that was not used, and the
 * gauge beside it sized itself to Claude's 1M window.
 */
const mocks = vi.hoisted(() => ({
  read: vi.fn(async () => ''),
  getProviders: vi.fn(async () => [] as unknown[]),
  getPrivacyDisclosure: vi.fn(),
  ackPrivacyDisclosure: vi.fn(),
}));

vi.mock('../../../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPrivacyDisclosure: mocks.getPrivacyDisclosure,
  ackPrivacyDisclosure: mocks.ackPrivacyDisclosure,
}));
vi.mock('../../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));

vi.mock('../../../ConfigContext', () => ({
  useConfig: () => ({ read: mocks.read, getProviders: mocks.getProviders }),
  usePrivacyTiersEnabled: () => true,
}));

// The GLOBAL selection throughout this file: the public model the user picked.
vi.mock('../../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    currentModel: 'claude-opus-5',
    currentProvider: 'claude_code',
    getCurrentModelAndProviderForDisplay: async () => ({
      model: 'claude-opus-5',
      provider: 'Claude Code',
    }),
    getCurrentModelDisplayName: async () => 'claude-opus-5',
    getCurrentProviderDisplayName: async () => 'Claude Code',
  }),
}));

const switchModal = vi.hoisted(() => ({ props: null as Record<string, unknown> | null }));
vi.mock('../subcomponents/SwitchModelModal', () => ({
  SwitchModelModal: (props: Record<string, unknown>) => {
    switchModal.props = props;
    return null;
  },
}));
/** Read through a function, so TypeScript does not narrow it after a reset. */
const lastSwitchProps = (): Record<string, unknown> | null => switchModal.props;

const dropdownRef = { current: null } as unknown as React.RefObject<HTMLDivElement>;

const PINNED = { provider: 'versa_azure', model: 'gpt-5.5-2026-04-24' };

const providerEntry = (name: string, display: string, tier: 'private' | 'public') => ({
  name,
  is_configured: true,
  provider_type: 'Builtin',
  metadata: { name, display_name: display, tier, runs_locally: false },
  affiliation: null,
  resolved_tier: tier,
});

/** The model menu's notes live in one InfoTip; its hidden description holds them. */
function modelNotes(): string {
  const id = screen.queryByTestId('model-notes-info')?.getAttribute('aria-describedby');
  return (id && document.getElementById(id)?.textContent) || '';
}

function renderBar(effectiveModel?: { provider: string; model: string }) {
  return render(
    <ModelsBottomBar
      sessionId="s1"
      privacyTier="private"
      effectiveModel={effectiveModel}
      dropdownRef={dropdownRef}
      setView={vi.fn()}
      alerts={[]}
    />
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  __resetDisclosureStoreForTests();
  mocks.getProviders.mockResolvedValue([
    providerEntry('versa_azure', 'Versa API Azure', 'private'),
    providerEntry('claude_code', 'Claude Code', 'public'),
  ]);
  mocks.getPrivacyDisclosure.mockResolvedValue({
    data: {
      title_template: '{provider} is not hosted by your institution.',
      long: 'LONG',
      short: 'SHORT',
      acknowledged: true,
    },
  });
});

describe('a chat bound to something other than the app-wide selection', () => {
  it('names the model that actually runs here, not the app-wide selection', async () => {
    renderBar(PINNED);
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Current model: GPT-5\.5\b/ })).toBeInTheDocument()
    );
    expect(screen.queryByText('Claude Opus 5')).toBeNull();
  });

  /**
   * Not just the name. The padlock and the tier word are read off the BOUND
   * provider's catalog row; reading the global provider's row would put a
   * "Public model" label under a private model's name — the precise
   * misattribution the chip's own comments were written against.
   */
  it('states the bound provider’s tier, not the selected one’s', async () => {
    renderBar(PINNED);
    const trigger = await screen.findByRole('button', { name: /Current model:/ });
    await waitFor(() => expect(trigger).toHaveAccessibleName(/Private model/));
    expect(trigger).not.toHaveAccessibleName(/Public model/);
  });

  it('names the chat’s own binding in the dropdown header, by display name', async () => {
    renderBar(PINNED);
    await screen.findByRole('button', { name: /Current model:/ });
    // `pointerDown`, not `click`: Radix's dropdown trigger opens on the pointer
    // event, exactly as the sibling suite in this directory does it.
    fireEvent.pointerDown(screen.getByLabelText(/Current model/), { button: 0, ctrlKey: false });
    await screen.findByText('Current model');
    // The name on its own line, by the display name the chip shows (T1 F2), its id in the
    // InfoTip beside it, then the provider by its display name.
    const menu = screen.getByRole('menu');
    expect(within(menu).getByText('GPT-5.5')).toBeInTheDocument();
    expect(
      within(menu).getByRole('button', { name: 'About the model id' })
    ).toHaveAccessibleDescription('Model: gpt-5.5-2026-04-24');
    await waitFor(() =>
      expect(screen.getByTestId('model-provider-line')).toHaveTextContent(/^Versa API Azure/)
    );
  });

  it('leaves a chat with no binding of its own showing the app-wide selection', async () => {
    renderBar(undefined);
    await waitFor(() =>
      expect(
        screen.getByRole('button', { name: /Current model: Claude Opus 5\b/ })
      ).toBeInTheDocument()
    );
    expect(screen.queryByText('GPT-5.5')).toBeNull();
  });

  /**
   * Round 3 / N1. The chip and gauge now state the chat's own binding for EVERY
   * chat that has one, so they disagree with the app-wide selection in every
   * chat older than the user's last model switch — the ordinary case. That
   * raises a question the chip alone cannot answer ("did my switch fail?"), and
   * this is where it is answered: inside the dropdown, which is what a reader
   * opens to ask the chip what model this chat is on.
   *
   * ⚠ Deliberately NOT a note above the composer. That surface belongs to the
   * privacy sentence, which is earned by a barrier and is rare; a standing
   * banner for the ordinary case would be near-permanent chrome restating what
   * the control beside it already says.
   */
  it('explains in the dropdown why the chip may differ from the app-wide choice', async () => {
    renderBar(PINNED);
    await screen.findByRole('button', { name: /Current model:/ });
    fireEvent.pointerDown(screen.getByLabelText(/Current model/), { button: 0, ctrlKey: false });

    await screen.findByTestId('model-notes-info');
    const notes = modelNotes();
    expect(notes).toContain(CHAT_KEEPS_ITS_MODEL_NOTE);
    // It names the mechanism, never privacy: this note appears on public chats
    // too, where privacy is not the cause.
    expect(notes).not.toMatch(/private/i);
  });

  it('says nothing when the chat runs on exactly what is selected', async () => {
    renderBar(undefined);
    await screen.findByRole('button', { name: /Current model:/ });
    fireEvent.pointerDown(screen.getByLabelText(/Current model/), { button: 0, ctrlKey: false });

    await screen.findByText('Current model');
    expect(modelNotes()).not.toContain(CHAT_KEEPS_ITS_MODEL_NOTE);
  });
});

/**
 * F3 — where there is no chat yet (Home), the chip names
 * the APP-WIDE selection, and a switch from it changes that selection for every
 * window. The dropdown says whose model it is and how far a change reaches,
 * beside the control that makes the change.
 */
describe('the chip where there is no chat yet', () => {
  const renderSessionless = () =>
    render(
      <ModelsBottomBar sessionId={null} dropdownRef={dropdownRef} setView={vi.fn()} alerts={[]} />
    );

  const openDropdown = async () => {
    await screen.findByRole('button', { name: /Current model:/ });
    fireEvent.pointerDown(screen.getByLabelText(/Current model/), { button: 0, ctrlKey: false });
  };

  it('heads its dropdown as the model for new chats, reaching every window', async () => {
    renderSessionless();
    await openDropdown();

    expect(await screen.findByText(NEW_CHATS_MODEL_HEADING)).toBeInTheDocument();
    expect(modelNotes()).toContain(NEW_CHATS_MODEL_NOTE);
    expect(screen.queryByText('Current model')).toBeNull();
  });

  it('keeps "Current model", and no such line, in a chat', async () => {
    renderBar(undefined);
    await openDropdown();

    expect(await screen.findByText('Current model')).toBeInTheDocument();
    expect(modelNotes()).not.toContain(NEW_CHATS_MODEL_NOTE);
  });

  /**
   * W2-PRV-6. An unsent chat (BaseChat with no session provides the pending
   * scope; Home does not) is a chat: its chip is about this chat, and its
   * switch holds a model for it rather than moving every new chat.
   */
  it('treats an unsent chat as a chat, and hands its switch the chat\u2019s own pick', async () => {
    const choose = vi.fn();
    switchModal.props = null;
    render(
      <PendingChatModelContext.Provider value={{ choose, tabId: 'tab-3' }}>
        <ModelsBottomBar sessionId={null} dropdownRef={dropdownRef} setView={vi.fn()} alerts={[]} />
      </PendingChatModelContext.Provider>
    );
    await openDropdown();

    expect(await screen.findByText('Current model')).toBeInTheDocument();
    expect(screen.queryByText(NEW_CHATS_MODEL_HEADING)).toBeNull();
    expect(modelNotes()).not.toContain(NEW_CHATS_MODEL_NOTE);

    fireEvent.click(await screen.findByText(MODEL_COPY.changeModel));
    await waitFor(() => expect(switchModal.props).not.toBeNull());
    // The chip's own door to `choose` (it asks MSG-PRIVATE-DRAFT-SWITCH first for a draft
    // dictated with private terms; `ModelsBottomBar.privateDraft.test.tsx`): a pick lands there.
    const pick = { name: 'gpt-5.2', provider: 'versa_azure' };
    (lastSwitchProps()?.onChooseForUnsentChat as (model: unknown) => void)(pick);
    expect(choose).toHaveBeenCalledWith(pick);
    // T3-SH-2: and the tab that names it, for "Use other provider".
    expect(lastSwitchProps()?.unsentChatTabId).toBe('tab-3');
  });

  it('gives Home\u2019s switch no unsent chat to hold a pick for', async () => {
    switchModal.props = null;
    renderSessionless();
    await openDropdown();
    fireEvent.click(await screen.findByText(MODEL_COPY.changeModel));
    await waitFor(() => expect(switchModal.props).not.toBeNull());
    expect(lastSwitchProps()?.onChooseForUnsentChat).toBeUndefined();
    expect(lastSwitchProps()?.unsentChatTabId).toBeUndefined();
  });
});
