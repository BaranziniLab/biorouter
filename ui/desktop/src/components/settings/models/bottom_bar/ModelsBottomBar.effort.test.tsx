import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import ModelsBottomBar, { joinSentences } from './ModelsBottomBar';
import { __resetDisclosureStoreForTests } from '../../../privacy/disclosureCopy';
import { MODEL_COPY } from '../../../bottom_menu/copy';
import { useSkillPicker } from '../../../bottom_menu/BottomMenuSkillSelection';
import { adoptMultiplexDraft, getMultiplexDraft } from '../../../bottom_menu/multiplexSwitch';
import { SKILLS_COPY } from '../../../bottom_menu/copy';
import { useSkillCatalog } from '../../../skills/useSkillCatalog';
import type { CatalogView } from '../../../../api';
import { askCommandSlot } from '../../../../shortcuts/commandSlots';
import {
  getReasoningEffort,
  REASONING_EFFORT_HELP,
  reasoningEffortForRequest,
  resetReasoningEffortForTests,
  setReasoningEffort,
} from '../../../../store/reasoningEffort';

/**
 * Spec 3.7: the model and the effort are ONE picker. The chip names the model
 * the way a person says it, plus a non-default effort ("GPT-5.6 Sol · Deep"),
 * and its padlock. The menu sets effort with labelled Quick, Normal and Deep segments.
 */
const mocks = vi.hoisted(() => ({
  model: 'gpt-5.6-sol-2026-07-09',
  read: vi.fn(async () => ''),
  getProviders: vi.fn(async () => [] as unknown[]),
  getPrivacyDisclosure: vi.fn(),
  ackPrivacyDisclosure: vi.fn(),
  config: {} as Record<string, unknown>,
  upsert: vi.fn(),
  skillCatalogHandler: vi.fn(),
  setSessionSkills: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('../../../../api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPrivacyDisclosure: mocks.getPrivacyDisclosure,
  ackPrivacyDisclosure: mocks.ackPrivacyDisclosure,
  skillCatalogHandler: mocks.skillCatalogHandler,
  refreshSkillCatalog: mocks.skillCatalogHandler,
  setSessionSkills: mocks.setSessionSkills,
}));
vi.mock('../../../../toasts', () => ({
  toastService: { error: mocks.toastError },
  toastInfo: vi.fn(),
}));
vi.mock('../../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));
vi.mock('../../../ConfigContext', () => ({
  useConfig: () => ({
    config: mocks.config,
    upsert: mocks.upsert,
    read: mocks.read,
    getProviders: mocks.getProviders,
  }),
  usePrivacyTiersEnabled: () => true,
}));
vi.mock('../../../ModelAndProviderContext', () => ({
  useModelAndProvider: () => ({
    currentModel: mocks.model,
    currentProvider: 'versa_azure',
    getCurrentModelAndProviderForDisplay: async () => ({
      model: mocks.model,
      provider: 'Versa API Azure',
    }),
    getCurrentModelDisplayName: async () => mocks.model,
    getCurrentProviderDisplayName: async () => 'Versa API Azure',
  }),
}));
vi.mock('../subcomponents/SwitchModelModal', () => ({ SwitchModelModal: () => null }));

const SCOPE = 'session:s1';

function renderChip(reasoningScope: string | null = SCOPE) {
  return render(
    <ModelsBottomBar
      sessionId="s1"
      privacyTier="private"
      setView={vi.fn()}
      reasoningScope={reasoningScope ?? undefined}
      hideAlertPopover
    />
  );
}

async function openMenu() {
  const chip = await screen.findByTestId('model-chip');
  fireEvent.pointerDown(chip, { button: 0, ctrlKey: false });
  return chip;
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.model = 'gpt-5.6-sol-2026-07-09';
  localStorage.clear();
  resetReasoningEffortForTests();
  __resetDisclosureStoreForTests();
  mocks.getProviders.mockResolvedValue([
    {
      name: 'versa_azure',
      is_configured: true,
      provider_type: 'Builtin',
      metadata: {
        name: 'versa_azure',
        display_name: 'Versa API Azure',
        tier: 'private',
        runs_locally: false,
      },
      affiliation: null,
      resolved_tier: 'private',
    },
  ]);
  mocks.getPrivacyDisclosure.mockResolvedValue({
    data: { title_template: '{provider}', long: 'LONG', short: 'SHORT', acknowledged: true },
  });
});

describe('the model and effort chip', () => {
  it('names the model without its date stamp, keeps the full id in its name', async () => {
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    // T1 F2: by the display name every surface shows; the id closes the accessible name.
    await waitFor(() => expect(chip).toHaveTextContent('GPT-5.6 Sol'));
    expect(chip).not.toHaveTextContent('2026-07-09');
    expect(chip).toHaveAccessibleName(
      /^Current model: GPT-5\.6 Sol \(.*\. Model: gpt-5\.6-sol-2026-07-09$/
    );
    // The padlock is the one mark, and the model's tier drives it.
    expect(await screen.findByTestId('privacy-badge')).toHaveAttribute('data-privacy', 'private');
  });

  it('names a Bedrock model, not its inference-profile id (V2-R6-2)', async () => {
    mocks.model = 'us.anthropic.claude-sonnet-4-5-20250929-v1:0';
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    await waitFor(() => expect(chip).toHaveTextContent('Claude Sonnet 4.5'));
    expect(chip).not.toHaveTextContent('us.anthropic');
    expect(chip).not.toHaveTextContent('v1:0');
    expect(chip).toHaveAccessibleName(
      /^Current model: Claude Sonnet 4\.5\b.*\. Model: us\.anthropic\.claude-sonnet-4-5-20250929-v1:0$/
    );
  });

  it('draws no Brain glyph and no affiliation glyph on the chip', async () => {
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    await screen.findByTestId('privacy-badge');
    // Two svgs at most: the padlock and the chevron.
    expect(chip.querySelector('.lucide-brain')).toBeNull();
    expect(chip.querySelector('[data-testid="affiliation-badge"]')).toBeNull();
  });

  it('keeps the default effort quiet and names a non-default one', async () => {
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    expect(chip).not.toHaveTextContent('Normal');
    expect(chip).toHaveAccessibleName(/Effort: Normal\. Model: gpt-5\.6-sol-2026-07-09$/);

    act(() => setReasoningEffort(SCOPE, 'deep'));
    await waitFor(() => expect(chip).toHaveTextContent('GPT-5.6 Sol · Deep'));
    expect(chip).toHaveAccessibleName(/Effort: Deep\. Model: gpt-5\.6-sol-2026-07-09$/);
  });

  it('reads its name as sentences with one period each, never two (V2-R8-5)', async () => {
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    await waitFor(() => expect(chip).toHaveAccessibleName(/Private model/));
    // The chat's tier sentence ends with its own period; the effort follows it
    // after one, not after a second one the join used to add.
    expect(chip).toHaveAccessibleName(
      'Current model: GPT-5.6 Sol (Private model). Private chat. Biorouter only lets private models, decision models included, read it. Effort: Normal. Model: gpt-5.6-sol-2026-07-09'
    );
    expect(chip.getAttribute('aria-label')).not.toContain('..');
  });

  it('on a chat its decision models made public, names which one after the chat’s tier (DR-33, M1-2)', async () => {
    render(
      <ModelsBottomBar
        sessionId="s1"
        privacyTier="public"
        privacyBasis={{
          source: 'monitor',
          label: 'Done',
          model: 'joey-1',
          place: 'Baseten',
          summary: 'monitor "Done" uses joey-1, a Baseten model',
        }}
        setView={vi.fn()}
        reasoningScope={SCOPE}
        hideAlertPopover
      />
    );
    const chip = await screen.findByTestId('model-chip');
    await waitFor(() =>
      expect(chip).toHaveAccessibleName(
        /Public chat: monitor "Done" uses joey-1\u00a0· Baseten\. Effort: Normal\. Model: gpt-5\.6-sol-2026-07-09$/
      )
    );
  });

  it('ends each part of the name once, and leaves the parts as written (V2-R8-5)', () => {
    expect(
      joinSentences([
        'Current model: m (Private model)',
        'Private chat. Biorouter only lets private models, decision models included, read it.',
        'Effort: Normal',
      ])
    ).toBe(
      'Current model: m (Private model). Private chat. Biorouter only lets private models, decision models included, read it. Effort: Normal'
    );
    expect(joinSentences(['Current model: m', 'Public chat', 'Effort: Deep'])).toBe(
      'Current model: m. Public chat. Effort: Deep'
    );
    // Parts left out leave no stray period; the last part is not given one.
    expect(joinSentences(['Current model: m', null, false, ''])).toBe('Current model: m');
    expect(joinSentences(['Current model: m', 'Private chat. It ends here.'])).toBe(
      'Current model: m. Private chat. It ends here.'
    );
  });

  it('shows all effort choices inside one segmented control, with no separate current value', async () => {
    const user = userEvent.setup();
    renderChip();
    const chip = await screen.findByTestId('model-chip');
    expect(chip).toHaveAttribute('aria-expanded', 'false');
    await openMenu();
    expect(chip).toHaveAttribute('aria-expanded', 'true');

    const section = await screen.findByRole('group', { name: MODEL_COPY.effortGroup });
    const control = within(section).getByRole('radiogroup', { name: MODEL_COPY.effortGroup });
    expect(
      within(control)
        .getAllByRole('radio')
        .map((radio) => radio.textContent)
    ).toEqual(['Quick', 'Normal', 'Deep']);
    expect(within(control).getByRole('radio', { name: 'Normal' })).toBeChecked();
    expect(screen.queryByRole('slider')).toBeNull();
    expect(screen.queryByRole('menuitemradio')).toBeNull();
    expect(within(section).queryByTestId('effort-value')).toBeNull();
    expect(section.querySelectorAll('svg')).toHaveLength(1);
    expect(control.querySelectorAll('[data-slot="segmented-thumb"]')).toHaveLength(1);
    expect(control).toHaveAccessibleDescription(REASONING_EFFORT_HELP);
    expect(
      within(section).getByRole('button', { name: `About ${MODEL_COPY.aboutEffort}` })
    ).toBeInTheDocument();

    act(() => within(control).getByRole('radio', { name: 'Normal' }).focus());
    await user.keyboard('{ArrowRight}');
    await waitFor(() => expect(getReasoningEffort(SCOPE)).toBe('deep'));
    expect(reasoningEffortForRequest(getReasoningEffort(SCOPE))).toBe('deep');
    expect(within(control).getByRole('radio', { name: 'Deep' })).toBeChecked();
    await waitFor(() => expect(chip).toHaveTextContent('GPT-5.6 Sol · Deep'));
    await user.keyboard('{Home}');
    expect(getReasoningEffort(SCOPE)).toBe('quick');
    await user.keyboard('{End}');
    expect(getReasoningEffort(SCOPE)).toBe('deep');
    await user.keyboard('{ArrowLeft}');
    await waitFor(() => expect(getReasoningEffort(SCOPE)).toBe('normal'));
    expect(screen.getByTestId('effort-section')).toBeInTheDocument();
  });

  it('applies a clicked segment immediately and keeps the menu open', async () => {
    const user = userEvent.setup();
    renderChip();
    await openMenu();
    const control = await screen.findByRole('radiogroup', { name: MODEL_COPY.effortGroup });
    await user.click(within(control).getByRole('radio', { name: 'Deep' }));
    expect(getReasoningEffort(SCOPE)).toBe('deep');
    await user.click(within(control).getByRole('radio', { name: 'Quick' }));
    expect(getReasoningEffort(SCOPE)).toBe('quick');
    expect(within(control).getByRole('radio', { name: 'Quick' })).toHaveFocus();
    expect(screen.getByTestId('effort-section')).toBeInTheDocument();
  });

  it('follows an effort set elsewhere while the menu is open', async () => {
    renderChip();
    await openMenu();
    const control = await screen.findByRole('radiogroup', { name: MODEL_COPY.effortGroup });
    act(() => setReasoningEffort(SCOPE, 'quick'));
    await waitFor(() =>
      expect(within(control).getByRole('radio', { name: 'Quick' })).toBeChecked()
    );
    expect(within(control).getByRole('radio', { name: 'Normal' })).not.toBeChecked();
  });

  it('reaches the selected segment with vertical arrows and leaves it the same way', async () => {
    const user = userEvent.setup();
    renderChip();
    await openMenu();
    const control = await screen.findByRole('radiogroup', { name: MODEL_COPY.effortGroup });
    const normal = within(control).getByRole('radio', { name: 'Normal' });
    const deep = within(control).getByRole('radio', { name: 'Deep' });
    const change = screen.getByRole('menuitem', { name: MODEL_COPY.changeModel });

    act(() => change.focus());
    await user.keyboard('{ArrowUp}');
    expect(normal).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('normal');
    // Up again leaves the segment for the "About effort" glyph above it, not a value.
    await user.keyboard('{ArrowUp}');
    expect(screen.getByTestId('effort-info')).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('normal');
    await user.keyboard('{ArrowDown}');
    expect(normal).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('normal');

    await user.keyboard('{ArrowRight}');
    await waitFor(() => expect(deep).toHaveFocus());
    expect(getReasoningEffort(SCOPE)).toBe('deep');
    await user.keyboard('{ArrowDown}');
    expect(change).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('deep');
    await user.keyboard('{ArrowUp}');
    expect(deep).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('deep');
  });

  // Tab leaves an open menu and Radix's Up and Down visit rows only, so the menu's InfoTips (the
  // dense affiliation badge's "UCSF. Covered by UCSF's agreements…", the "About effort" glyph) had
  // no key that reached them: their words were the pointer's alone.
  it('reaches the affiliation badge and the About glyphs with Up, and Enter keeps a tip', async () => {
    mocks.getProviders.mockResolvedValue([
      {
        name: 'versa_azure',
        is_configured: true,
        provider_type: 'Builtin',
        metadata: {
          name: 'versa_azure',
          display_name: 'Versa API Azure',
          tier: 'private',
          runs_locally: false,
        },
        affiliation: { kind: 'institutions', institutions: [{ id: 'ucsf', display_name: 'UCSF' }] },
        resolved_tier: 'private',
      },
    ]);
    const user = userEvent.setup();
    renderChip();
    await openMenu();
    const badge = await screen.findByTestId('affiliation-badge');
    const change = screen.getByRole('menuitem', { name: MODEL_COPY.changeModel });

    act(() => change.focus());
    const stops: (string | null)[] = [];
    for (let step = 0; step < 5; step++) {
      await user.keyboard('{ArrowUp}');
      const at = document.activeElement;
      stops.push(
        at?.getAttribute('role') === 'radio'
          ? at.textContent
          : (at?.getAttribute('data-testid') ?? null)
      );
    }
    // The model id's InfoTip beside the model's name (T1 F2) is the topmost stop, and holds.
    expect(stops).toEqual([
      'Normal',
      'effort-info',
      'affiliation-badge',
      'model-id-info',
      'model-id-info',
    ]);
    await user.keyboard('{ArrowDown}');
    expect(badge).toHaveFocus();
    expect(getReasoningEffort(SCOPE)).toBe('normal');

    await user.keyboard('{Enter}');
    await waitFor(() => expect(badge).toHaveAttribute('data-pinned', 'true'));
    expect(screen.getByRole('menu')).toBeInTheDocument();
  });

  it('closes on Escape from a segment and gives focus back to the chip', async () => {
    const user = userEvent.setup();
    renderChip();
    const chip = await openMenu();
    const normal = await screen.findByRole('radio', { name: 'Normal' });
    act(() => normal.focus());
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByTestId('effort-section')).toBeNull());
    await waitFor(() => expect(chip).toHaveFocus());
  });

  it('is a model picker only when no effort scope is given', async () => {
    renderChip(null);
    await openMenu();
    await screen.findByText(MODEL_COPY.changeModel);
    expect(screen.queryByRole('radiogroup')).toBeNull();
    expect(screen.queryByText(MODEL_COPY.effortGroup)).toBeNull();
  });

  it('offers Change model with an ellipsis and no trailing icon', async () => {
    renderChip();
    await openMenu();
    const change = await screen.findByRole('menuitem', { name: MODEL_COPY.changeModel });
    expect(change.querySelector('svg')).toBeNull();
    expect(change).not.toHaveAttribute('title');
    // Lead/worker mode is retired: the default worker model is a Settings row.
    expect(screen.getAllByRole('menuitem')).toHaveLength(1);
  });

  it('keeps the chat’s privacy line visible in the menu', async () => {
    renderChip();
    await openMenu();
    expect(await screen.findByTestId('chat-privacy-line')).toHaveTextContent(/^Private chat/);
  });
});

/**
 * The Multiplex Context's own switch, under the levels (owner, 2027-01-01). One catalog feeds it
 * and the `+` menu's Multiplex row, as in `ChatInput`.
 */
describe('the Multiplex switch', () => {
  const catalogWith = (on: boolean | null): CatalogView => ({
    generation: 1,
    roots: [],
    bundles: [],
    skills:
      on === null
        ? []
        : [
            {
              name: 'multiplex',
              description: '',
              slug: 'multiplex',
              directory: '/skills/multiplex',
              sourceRoot: '/skills',
              source: { kind: 'biorouter', extension: null, label: 'Biorouter' },
              bundle: null,
              builtin: true,
              state: {
                machineEnabled: true,
                session: 'default',
                sessionViaBundle: false,
                hiddenContext: !on,
                effective: on,
              },
            },
          ],
  });
  const serve = (on: boolean | null) =>
    mocks.skillCatalogHandler.mockResolvedValue({ data: catalogWith(on) });

  function Composer({ sessionId, scope }: { sessionId: string | null; scope: string }) {
    const catalog = useSkillCatalog(sessionId);
    const picker = useSkillPicker(sessionId, { open: false, catalog });
    const row = picker.contexts?.rows.find(({ context }) => context.id === 'multiplex');
    return (
      <>
        <ModelsBottomBar
          sessionId={sessionId}
          setView={vi.fn()}
          reasoningScope={scope}
          skillCatalog={catalog}
          hideAlertPopover
        />
        <output data-testid="plus-row">{String(row?.checked)}</output>
      </>
    );
  }
  async function open(sessionId: string | null = 's1', scope = SCOPE) {
    render(<Composer sessionId={sessionId} scope={scope} />);
    await waitFor(() => expect(mocks.skillCatalogHandler).toHaveBeenCalled());
    const chip = await openMenu();
    const toggle = await screen.findByRole('switch', { name: MODEL_COPY.multiplex });
    return { chip, toggle, plusRow: screen.getByTestId('plus-row') };
  }

  beforeEach(() => {
    mocks.config = {};
    serve(false);
    mocks.setSessionSkills.mockReset();
    mocks.setSessionSkills.mockImplementation(async ({ body }: { body: { add: string[] } }) => ({
      data: { catalog: catalogWith(body.add.length > 0), sessionAdd: [], sessionRemove: [] },
    }));
  });

  it('is off, and in a chat switches that chat alone, in step with the + menu’s row', async () => {
    const user = userEvent.setup();
    const { chip, toggle, plusRow } = await open();
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    expect(toggle).toHaveAccessibleDescription(MODEL_COPY.multiplexHelp);
    expect(chip).not.toHaveTextContent('Multiplex');

    await user.click(toggle);
    await waitFor(() => expect(chip).toHaveTextContent('GPT-5.6 Sol · Multiplex'));
    expect(toggle).toBeChecked();
    expect(plusRow).toHaveTextContent('true');
    expect(chip).toHaveAccessibleName(/Effort: Normal\. Multiplex on\. Model:/);
    act(() => setReasoningEffort(SCOPE, 'deep'));
    await waitFor(() => expect(chip).toHaveTextContent('GPT-5.6 Sol · Deep · Multiplex'));
    expect(screen.getByRole('menu')).toBeInTheDocument();

    await user.click(toggle);
    await waitFor(() => expect(chip).toHaveTextContent(/Deep$/));
    expect(toggle).not.toBeChecked();
    expect(plusRow).toHaveTextContent('false');
    expect(mocks.setSessionSkills.mock.calls.map(([request]) => request)).toMatchObject([
      {
        body: { sessionId: 's1', add: ['multiplex'], remove: [] },
        headers: { 'X-User-Action': 'test-key' },
      },
      { body: { sessionId: 's1', add: [], remove: ['multiplex'] } },
    ]);
    expect(mocks.upsert).not.toHaveBeenCalled();
  });

  it('goes back and says why when the daemon refuses', async () => {
    mocks.setSessionSkills.mockRejectedValue('private chat');
    const user = userEvent.setup();
    const { chip, toggle, plusRow } = await open();
    await waitFor(() => expect(toggle).toBeEnabled());
    await user.click(toggle);
    await waitFor(() =>
      expect(mocks.toastError).toHaveBeenCalledWith({
        title: SKILLS_COPY.updateFailedTitle,
        msg: SKILLS_COPY.updateFailed('private chat'),
      })
    );
    expect(toggle).not.toBeChecked();
    expect(plusRow).toHaveTextContent('false');
    expect(chip).not.toHaveTextContent('Multiplex');
  });

  it('can only be switched off outside Autonomous mode, and the chip does not name it', async () => {
    mocks.config = { BIOROUTER_MODE: 'smart_approve' };
    serve(true);
    const user = userEvent.setup();
    const { chip, toggle, plusRow } = await open();
    await waitFor(() => expect(plusRow).toHaveTextContent('true'));
    expect(toggle).toHaveAccessibleDescription(MODEL_COPY.multiplexNeedsAutonomous);
    expect(chip).not.toHaveTextContent('Multiplex');
    await user.click(toggle);
    await waitFor(() => expect(plusRow).toHaveTextContent('false'));
    expect(toggle).toBeDisabled();
  });

  it('is disabled when the catalog lists no Multiplex', async () => {
    serve(null);
    const { toggle } = await open();
    await waitFor(() => expect(toggle).toHaveAccessibleDescription(SKILLS_COPY.contextUnavailable));
    expect(toggle).toBeDisabled();
  });

  it('is a stop for Up and Down, and Space and Enter switch it with the menu open', async () => {
    const user = userEvent.setup();
    const { toggle } = await open();
    await waitFor(() => expect(toggle).toBeEnabled());
    act(() => screen.getByRole('radio', { name: 'Normal' }).focus());
    await user.keyboard('{ArrowDown}');
    expect(screen.getByTestId('multiplex-info')).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(toggle).toHaveFocus();
    await user.keyboard(' ');
    await waitFor(() => expect(toggle).toBeChecked());
    await user.keyboard('{Enter}');
    await waitFor(() => expect(toggle).not.toBeChecked());
    expect(toggle).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(screen.getByRole('menuitem', { name: MODEL_COPY.changeModel })).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(toggle).toHaveFocus();
  });

  it('before a chat exists is a draft: nothing is saved until the chat is created', async () => {
    const user = userEvent.setup();
    const { chip, toggle, plusRow } = await open(null, 'draft:home');
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    expect(toggle).toBeChecked();
    expect(chip).toHaveTextContent('GPT-5.6 Sol · Multiplex');
    expect(getMultiplexDraft('draft:home')).toBe(true);
    expect(getMultiplexDraft('draft:another tab')).toBeUndefined();
    // Every new chat's default, the `+` row here, is not what this changed.
    expect(plusRow).toHaveTextContent('false');
    expect(mocks.upsert).not.toHaveBeenCalled();
    expect(mocks.setSessionSkills).not.toHaveBeenCalled();

    await act(() => adoptMultiplexDraft('draft:home', 'new-chat', true));
    expect(mocks.setSessionSkills.mock.calls[0][0]).toMatchObject({
      body: { sessionId: 'new-chat', add: ['multiplex'], remove: [] },
      headers: { 'X-User-Action': 'test-key' },
    });
    expect(toggle).not.toBeChecked();
  });

  it('keeps no draft that says what the default says', async () => {
    const user = userEvent.setup();
    const { toggle } = await open(null, 'draft:home');
    await waitFor(() => expect(toggle).toBeEnabled());
    await user.click(toggle);
    await user.click(toggle);
    expect(getMultiplexDraft('draft:home')).toBeUndefined();
    await adoptMultiplexDraft('draft:home', 'new-chat', getMultiplexDraft('draft:home'));
    expect(mocks.setSessionSkills).not.toHaveBeenCalled();
  });
});

describe('the key for the model and the effort', () => {
  it('opens the menu with the keyboard on the effort in use, and a click starts at the top', async () => {
    setReasoningEffort(SCOPE, 'deep');
    renderChip();
    await screen.findByTestId('model-chip');
    act(() => void expect(askCommandSlot('model')).toBe(true));
    await waitFor(() => expect(screen.getByRole('radio', { name: /Deep/ })).toHaveFocus());

    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    await openMenu();
    await screen.findByRole('menu');
    expect(screen.getByRole('radio', { name: /Deep/ })).not.toHaveFocus();
  });

  it('is for the pane in use, and never for one set aside', async () => {
    const chip = (props: Record<string, unknown>) => (
      <div {...props}>
        <ModelsBottomBar sessionId="s1" privacyTier="private" setView={vi.fn()} hideAlertPopover />
      </div>
    );
    const { rerender } = render(chip({ 'data-active-group': 'false' }));
    await screen.findByTestId('model-chip');
    expect(askCommandSlot('model')).toBe(false);
    rerender(chip({ inert: true }));
    expect(askCommandSlot('model')).toBe(false);
    rerender(chip({ 'data-active-group': 'true' }));
    act(() => void expect(askCommandSlot('model')).toBe(true));
    expect(await screen.findByRole('menu')).toBeInTheDocument();
  });
});
