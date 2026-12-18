import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import PrivacyPanel, { DISABLE_PHRASE, PRIVACY_TIERS_KEY } from './PrivacyPanel';
import { PRIVACY_TIERS_RECORD_KEY } from './privacyTiers';
import { currentModelRowCopy, privacyOffStripCopy, privacyRowCopy } from './copy';
import { __resetDisclosureStoreForTests } from '../../privacy/disclosureCopy';

const mocks = vi.hoisted(() => ({
  value: undefined as unknown,
  config: undefined as Record<string, unknown> | undefined,
  read: vi.fn(),
  upsert: vi.fn(),
  getPrivacyDisclosure: vi.fn(),
  ackPrivacyDisclosure: vi.fn(),
}));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({ read: mocks.read, upsert: mocks.upsert, config: mocks.config }),
}));

// Task 30A: the panel's permanent statement is SERVED, so the test serves it.
// ⚠ The fixture is deliberately not the product's sentence — Step 5's gate (1)
// counts definitions of that sentence across `ui/desktop/src/` and expects one,
// and a test file is not exempt from a `--include='*.tsx'` grep.
vi.mock('../../../api', () => ({
  getPrivacyDisclosure: mocks.getPrivacyDisclosure,
  ackPrivacyDisclosure: mocks.ackPrivacyDisclosure,
}));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'test-key' }),
}));

const SERVED_LONG =
  'SERVED-COPY-MARKER — this model can read files on this computer.\n\nBiorouter does stop three things.';

/** The model row's help mark, which carries the statement about non-private models. */
const modelHelp = () =>
  screen.queryByRole('button', { name: `About ${currentModelRowCopy.label}` });
/**
 * The statement as it is announced: the node the help mark names with `aria-describedby`. It is in
 * the page whether or not the card is open, so reading it here proves a screen reader gets it.
 */
const statement = () =>
  document.getElementById(modelHelp()?.getAttribute('aria-describedby') ?? 'no-help-mark');
const findStatement = async () => {
  await waitFor(() => expect(statement()).not.toBeNull());
  return statement()!;
};
/** The card the help mark opens. */
const card = () => document.querySelector<HTMLElement>('[data-slot="info-tip-content"]');
const switchRow = () =>
  document.querySelector<HTMLElement>(
    '[data-slot="setting-row"][data-setting-id="privacy.tiers"]'
  )!;

describe('Settings > Privacy', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    // The served copy is held in module state (one install, one disclosure), so
    // it outlives `cleanup()` and has to be dropped between tests.
    __resetDisclosureStoreForTests();
    mocks.value = undefined;
    mocks.config = undefined;
    mocks.read.mockImplementation(async () => mocks.value);
    // A STATEFUL stand-in for the daemon: a write that resolves is a write that
    // landed, so a later read sees it. The panel now reads the key back after
    // every write (P-05), and a mock whose `read` ignored its own `upsert` would
    // make every success look like a refusal.
    mocks.upsert.mockImplementation(async (_key: string, value: unknown) => {
      mocks.value = value;
    });
    mocks.getPrivacyDisclosure.mockResolvedValue({
      data: {
        title_template: '{provider} is not hosted by your institution.',
        long: SERVED_LONG,
        short: 'SERVED-SHORT-MARKER',
        acknowledged: false,
      },
    });
    mocks.ackPrivacyDisclosure.mockResolvedValue({ data: undefined });
  });

  it('defaults to on when the key is absent', async () => {
    render(<PrivacyPanel />);
    await waitFor(() =>
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeChecked()
    );
  });

  it('is a region named by its heading, as every other settings section is', async () => {
    render(<PrivacyPanel />);
    const region = await screen.findByRole('region', { name: 'Privacy' });
    expect(region).toHaveAttribute('data-privacy-panel');
    // The heading carries the same 12px inset as every SettingSection title (br-setting-section-*),
    // so PRIVACY lines up with GENERAL; a bare header stood 12px to the left of them.
    expect(screen.getByRole('heading', { level: 2, name: 'Privacy' })).toHaveClass(
      'br-setting-section-title'
    );
  });

  it('does not turn off on a single click — it asks for the phrase first', async () => {
    const user = userEvent.setup();
    render(<PrivacyPanel />);
    await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));

    await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
    expect(mocks.upsert).not.toHaveBeenCalled();

    // All four sentences, and the two a user cannot reconstruct for themselves.
    const dialog = screen.getByTestId('privacy-disable-confirm');
    expect(dialog).toHaveTextContent(/every.*privacy guardrail on this machine/i);
    expect(dialog).toHaveTextContent(/read and write your knowledge bases/i);
    // T3-SH-8: the app calls them Public models everywhere else.
    expect(dialog).toHaveTextContent(/Public models will be able to call your private extensions/);
    expect(dialog).not.toHaveTextContent(/Commercial models/);
    expect(dialog).toHaveTextContent(/stops recording which chats touched private/i);
    expect(dialog).toHaveTextContent(/cannot go back and mark anything that happened/i);
    // The box is a fill and not an outline (owner message 13, R-27): the subtle fill, an edge kept
    // transparent (forced colours still draw it, nothing moves) and the surface class that rests the
    // phrase field and Cancel one ground back, so neither is fill on fill.
    expect(dialog).toHaveClass('bg-background-fill', 'border-transparent', 'br-fill-surface');
    expect(dialog).not.toHaveClass('border-border-subtle');
  });

  it('compares the phrase exactly, then writes with the confirmation', async () => {
    const user = userEvent.setup();
    render(<PrivacyPanel />);
    await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));
    await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));

    const field = screen.getByLabelText('Confirmation phrase');
    const button = screen.getByRole('button', { name: /Turn off privacy tiers/ });

    // Lower case is NOT the phrase. This is the assertion that fails a
    // `toLowerCase()` or a `trim()` creeping into the comparison.
    await user.type(field, DISABLE_PHRASE.toLowerCase());
    expect(button).toBeDisabled();

    await user.clear(field);
    await user.type(field, DISABLE_PHRASE);
    expect(button).toBeEnabled();

    await user.click(button);
    await waitFor(() =>
      expect(mocks.upsert).toHaveBeenCalledWith(PRIVACY_TIERS_KEY, 'off', false, DISABLE_PHRASE)
    );
  });

  it('shows the persistent strip while enforcement is off, and turning it back on needs no phrase', async () => {
    const user = userEvent.setup();
    mocks.value = 'off';
    render(<PrivacyPanel />);

    await waitFor(() =>
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).not.toBeChecked()
    );
    expect(screen.getByTestId('privacy-enforcement-off-strip')).toHaveTextContent(
      /Privacy tiers are off/i
    );

    await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
    await waitFor(() =>
      expect(mocks.upsert).toHaveBeenCalledWith(PRIVACY_TIERS_KEY, 'on', false, DISABLE_PHRASE)
    );
  });

  /**
   * Vision round 8, V4-R7-6. A bare `<strong>` takes preflight's `bolder`, which computes to 700, and
   * the type system draws only 400 and 600. jsdom runs no cascade, so this pins the class on each of
   * the four runs; `privacyPanelEmphasisWeight.browser.test.tsx` reads the computed weight in
   * Chromium. Presentation only: the words and the test ids are the ones the cases above assert.
   */
  describe('emphasis weight', () => {
    const strongs = (root: HTMLElement) => [...root.querySelectorAll('strong')];

    it('draws the strip headline and the not-stopped line at 600 while enforcement is off', async () => {
      mocks.value = 'off';
      render(<PrivacyPanel />);
      const strip = await screen.findByTestId('privacy-enforcement-off-strip');
      const panel = strip.closest<HTMLElement>('[data-privacy-panel]')!;
      expect(strongs(strip)).toHaveLength(1);
      expect(strongs(panel).map((el) => el.textContent?.trim())).toContain(
        'Those three are not being stopped right now. Privacy tiers are off on this machine.'
      );
      for (const el of strongs(panel))
        expect(el, el.textContent ?? '').toHaveClass('font-semibold');
    });

    it('draws "every" and the second consequence at 600 in the turn-off confirmation', async () => {
      const user = userEvent.setup();
      render(<PrivacyPanel />);
      await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));
      await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));

      const confirm = screen.getByTestId('privacy-disable-confirm');
      expect(strongs(confirm).map((el) => el.textContent?.trim())).toEqual([
        'every',
        'While it is off, Biorouter stops recording which chats touched private material.',
      ]);
      for (const el of strongs(confirm))
        expect(el, el.textContent ?? '').toHaveClass('font-semibold');
    });
  });

  /**
   * Vision round 2, V4-R2-1. The loading branch used to be a 64px skeleton that the loaded section
   * (header, the served statement, the switch row: about 250px) replaced when the daemon answered,
   * so every row below it moved on each open of the App tab. The section is now the same tree from
   * its first render: nothing mounts, unmounts or reorders when the answer lands, and the switch
   * is held at its place unpainted. jsdom computes no layout, so this pins the structure that makes
   * the geometry equal; the measured shift is in the workstream notes.
   */
  describe('before the daemon has answered', () => {
    /** A `read` that waits for `release()`, so a render can be inspected before the answer. */
    function holdReads() {
      let release: () => void = () => {};
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      mocks.read.mockImplementation(async () => {
        await gate;
        return mocks.value;
      });
      return release;
    }

    /** The section's children, by what they are, in the order they sit. */
    const landmarks = () => {
      const section = document.querySelector('[data-privacy-panel]')!;
      return {
        section,
        heading: screen.queryByRole('heading', { level: 2, name: 'Privacy' }),
        statement: statement(),
        row: switchRow(),
        order: Array.from(section.querySelectorAll('h2, [data-testid], [data-slot="setting-row"]'))
          .map((node) => node.getAttribute('data-testid') ?? node.getAttribute('data-slot') ?? 'h2')
          .join(' > '),
      };
    };

    it('is already the loaded layout, with no stand-in block', async () => {
      const release = holdReads();
      render(<PrivacyPanel />);
      // The served statement arrives on its own request, not on the switch's.
      await findStatement();

      const before = landmarks();
      expect(before.heading).not.toBeNull();
      expect(before.row).not.toBeNull();
      expect(before.row).toHaveTextContent('Privacy tiers');
      expect(document.querySelector('[data-slot="skeleton"]')).toBeNull();
      expect(before.order).toBe('h2 > privacy-current-model > setting-row');

      release();
      await waitFor(() =>
        expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeChecked()
      );

      // The same nodes, the same order: nothing was swapped for something taller.
      const after = landmarks();
      expect(after.section).toBe(before.section);
      expect(after.heading).toBe(before.heading);
      expect(after.statement).toBe(before.statement);
      expect(after.row).toBe(before.row);
      expect(after.order).toBe(before.order);
    });

    it('holds the switch at its place unpainted, and never shows it as on', async () => {
      const release = holdReads();
      render(<PrivacyPanel />);
      await findStatement();

      const held = document.querySelector('[data-slot="switch"]') as HTMLElement;
      expect(held).not.toBeNull();
      expect(held).toHaveAttribute('data-pending');
      expect(held).toBeDisabled();
      expect(held.style.visibility).toBe('hidden');
      expect(held).toHaveAttribute('aria-checked', 'false');
      // Out of the accessibility tree and the tab order until it has a value.
      expect(screen.queryByRole('switch', { name: /Privacy tiers/ })).toBeNull();

      release();
      const live = await screen.findByRole('switch', { name: /Privacy tiers/ });
      expect(live).toBe(held);
      expect(live).not.toHaveAttribute('data-pending');
      expect(live).toBeEnabled();
    });

    it('claims nothing about enforcement being off until it has heard that it is', async () => {
      mocks.value = 'off';
      const release = holdReads();
      render(<PrivacyPanel />);
      await findStatement();

      // `enabled` is unknown, which is not off: no strip, and the statement's "not being stopped
      // right now" line is not printed over a machine that may be protected.
      expect(screen.queryByTestId('privacy-enforcement-off-strip')).toBeNull();
      expect(statement()).not.toHaveTextContent(/not being stopped/i);

      release();
      expect(await screen.findByTestId('privacy-enforcement-off-strip')).toBeInTheDocument();
      expect(statement()).toHaveTextContent(/not being stopped/i);
    });
  });

  it('a refused write leaves the switch showing what is true, not what was asked', async () => {
    const user = userEvent.setup();
    mocks.upsert.mockRejectedValue(new Error('403 Forbidden'));
    render(<PrivacyPanel />);
    await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));

    await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
    await user.type(screen.getByLabelText('Confirmation phrase'), DISABLE_PHRASE);
    await user.click(screen.getByRole('button', { name: /Turn off privacy tiers/ }));

    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('403'));
    expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeChecked();
  });

  /**
   * P-05. The reported defect was that this control had no end state at all —
   * it sat in `busy` forever, because the daemon never answered. The daemon's
   * half of that is fixed where it belongs (a bounded system-auth prompt), and
   * cannot be exercised here: jsdom has no macOS XPC to leave unanswered.
   *
   * What IS the renderer's own responsibility, and is what these three cover:
   * once an answer arrives, the control must land on a state that is TRUE, in
   * both directions, and must always come back out of `busy`.
   */
  describe('the control always ends in a definite state', () => {
    it('reports a write the daemon accepted but did not apply, instead of showing it as done', async () => {
      const user = userEvent.setup();
      // Resolves — no throw — but the value does not move. This is precisely
      // what the generated API client did on a 403 before `throwOnError` was
      // set on it, and the panel must not be the thing that depends on that.
      mocks.upsert.mockResolvedValue(undefined);
      render(<PrivacyPanel />);
      await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));

      await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
      await user.type(screen.getByLabelText('Confirmation phrase'), DISABLE_PHRASE);
      await user.click(screen.getByRole('button', { name: /Turn off privacy tiers/ }));

      await waitFor(() =>
        expect(screen.getByTestId('privacy-toggle-error')).toHaveTextContent(/did not apply/i)
      );
      // The switch shows what is TRUE, and the "tiers are off" strip — the
      // thing that would tell a user their machine is unprotected — is absent.
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeChecked();
      expect(screen.queryByTestId('privacy-enforcement-off-strip')).toBeNull();
    });

    it('says so when turning protection back ON fails', async () => {
      const user = userEvent.setup();
      mocks.value = 'off';
      // The ON direction opens no confirmation dialog, which is exactly why
      // this needs its own test: the refusal used to be rendered INSIDE that
      // dialog, so this whole direction failed in silence.
      mocks.upsert.mockRejectedValue(new Error('the daemon refused'));
      render(<PrivacyPanel />);
      await waitFor(() =>
        expect(screen.getByRole('switch', { name: /Privacy tiers/ })).not.toBeChecked()
      );

      await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));

      await waitFor(() =>
        expect(screen.getByTestId('privacy-toggle-error')).toHaveTextContent(/refused/i)
      );
      expect(screen.queryByTestId('privacy-disable-confirm')).toBeNull();
    });

    it('comes back out of busy on every path, so the control is never left inert', async () => {
      const user = userEvent.setup();
      mocks.upsert.mockRejectedValue(new Error('403 Forbidden'));
      render(<PrivacyPanel />);
      await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));

      await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
      await user.type(screen.getByLabelText('Confirmation phrase'), DISABLE_PHRASE);
      await user.click(screen.getByRole('button', { name: /Turn off privacy tiers/ }));
      await waitFor(() => expect(screen.getByTestId('privacy-toggle-error')).toBeInTheDocument());

      // `disabled={busy}` on both, so a control still disabled after the answer
      // arrived is the permanent-spinner bug in its renderer-side form.
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeEnabled();
      expect(screen.getByRole('button', { name: /Turn off privacy tiers/ })).toBeEnabled();
    });
  });

  /**
   * Task 30A (issue #56, DR-17 requirement 3). The panel is the surface anyone
   * can go back to, so it carries the disclosure permanently — in BOTH toggle
   * positions, because DR-15 turns off enforcement and not the truth.
   */
  describe('the non-private-model disclosure', () => {
    it('states what a public model can reach, above the switch, with enforcement ON', async () => {
      render(<PrivacyPanel />);
      const words = await findStatement();
      expect(words).toHaveTextContent(/can read files on this computer/i);

      // Above the switch, not below it: a user who reads the first thing on the
      // screen must meet the limit before the control. Both the words and the mark that opens them.
      for (const node of [words, modelHelp()!]) {
        expect(
          node.compareDocumentPosition(switchRow()) & Node.DOCUMENT_POSITION_FOLLOWING
        ).toBeTruthy();
      }
    });

    // Owner, 2026-12-14: good to have, too heavy at rest. The statement folds behind the help mark
    // every other row explains itself with, and it still has to open whole, stay when it is asked
    // to, and reach a person who uses no pointer.
    it('shows no paragraph at rest: two rows, each with its help mark', async () => {
      render(<PrivacyPanel />);
      await findStatement();
      const panel = screen.getByRole('region', { name: 'Privacy' });
      expect(card()).toBeNull();
      expect(within(panel).getAllByRole('button')).toHaveLength(2);
      expect(panel.querySelectorAll('[data-slot="setting-row"]')).toHaveLength(2);
      for (const prose of panel.querySelectorAll('p')) {
        expect(prose.closest('.sr-only'), prose.textContent ?? '').not.toBeNull();
      }
      // The switch's own sentence folds too, and the switch still hears it.
      const sentence = within(panel).getByText(privacyRowCopy.help);
      expect(sentence).toHaveClass('sr-only');
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toHaveAccessibleDescription(
        privacyRowCopy.help
      );
    });

    it('opens every word of it on a click, keeps it open, and closes on Escape', async () => {
      const user = userEvent.setup();
      render(<PrivacyPanel />);
      const words = await findStatement();
      await user.click(modelHelp()!);
      expect(modelHelp()).toHaveAttribute('data-pinned', 'true');
      // The card is the same nodes drawn again: the title, then each served paragraph.
      expect(card()!.innerHTML).toBe(words.innerHTML);
      expect([...card()!.querySelectorAll('p')].map((p) => p.textContent)).toEqual([
        'A non-private model is not hosted by your institution.',
        ...SERVED_LONG.split('\n\n'),
      ]);
      await user.unhover(modelHelp()!);
      expect(card()).not.toBeNull();
      await user.keyboard('{Escape}');
      await waitFor(() => expect(card()).toBeNull());
    });

    it('opens from the keyboard alone', async () => {
      const user = userEvent.setup();
      render(<PrivacyPanel />);
      await findStatement();
      await user.tab();
      expect(modelHelp()).toHaveFocus();
      expect(card(), 'Tab previews it').not.toBeNull();
      await user.keyboard('{Enter}');
      expect(modelHelp()).toHaveAttribute('data-pinned', 'true');
      await user.tab();
      await waitFor(() => expect(card()).not.toHaveTextContent('SERVED-COPY-MARKER'));
    });

    it('the panel states the limit even when enforcement is off', async () => {
      const user = userEvent.setup();
      mocks.value = 'off';
      render(<PrivacyPanel />);

      // The strip's consequence is one click away, under "What this means" (owner, 2026-11-13).
      const strip = await screen.findByTestId('privacy-enforcement-off-strip');
      expect(strip).not.toHaveTextContent(/enforcement off/i);
      await user.click(
        within(strip).getByRole('button', { name: privacyOffStripCopy.whatThisMeans })
      );
      expect(strip).toHaveTextContent(/Every badge in the app reads enforcement off/i);
      expect(strip).toHaveTextContent(
        /Turning them back on restores them for what is already marked private/i
      );
      expect(await findStatement()).toHaveTextContent(/can read files on this computer/i);
    });

    it('with the feature off, it does not repeat the guarantee as though it still held', async () => {
      // The served copy says Biorouter "does stop three things". With the master
      // switch off it stops none of them, so a panel that reprinted that
      // paragraph unqualified would be making a false statement on the very
      // screen the user just used to turn it off.
      mocks.value = 'off';
      render(<PrivacyPanel />);
      expect(await findStatement()).toHaveTextContent(/not being stopped/i);
      // What is on the page without opening anything: the strip that says they are off.
      expect(screen.getByTestId('privacy-enforcement-off-strip')).toHaveTextContent(
        /Privacy tiers are off/i
      );
    });

    it('renders nothing rather than inventing prose when the copy cannot be fetched', async () => {
      mocks.getPrivacyDisclosure.mockRejectedValue(new Error('offline'));
      render(<PrivacyPanel />);
      await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));
      await waitFor(() => expect(mocks.getPrivacyDisclosure).toHaveBeenCalled());
      // The row stays, with no mark that would open an empty card.
      expect(screen.getByTestId('privacy-current-model')).toBeInTheDocument();
      expect(modelHelp()).toBeNull();
      expect(screen.getByRole('region', { name: 'Privacy' }).querySelector('p')).toBeNull();
    });
  });

  /**
   * H3 (2026-09-10 security test drive). The composer's off-state note sends
   * the user here, so this strip carries the same account of how the switch
   * got to off and where it is recorded — and re-reads it after the user's own
   * flip, so it never quotes a stale "outside the app" beside a change they
   * just made.
   */
  describe('where the switch is recorded, and how it got to off', () => {
    const PATH = '/Users/someone/.config/biorouter/privacy-tiers.json';
    let record: unknown = null;

    beforeEach(() => {
      record = null;
      // Key-aware: the switch and its record are two keys on one surface.
      mocks.read.mockImplementation(async (key: string) =>
        key === PRIVACY_TIERS_RECORD_KEY ? record : mocks.value
      );
    });

    it('says the switch was turned off outside the app, and where it is recorded', async () => {
      mocks.value = 'off';
      record = { enabled: false, origin: 'unrecorded', path: PATH, last_change: null };
      render(<PrivacyPanel />);

      const strip = await screen.findByTestId('privacy-enforcement-off-strip');
      await waitFor(() => expect(strip).toHaveTextContent(/turned off outside the app/i));
      expect(strip).toHaveTextContent(PATH);
    });

    it('re-reads the record after the user turns the tiers off here', async () => {
      const user = userEvent.setup();
      mocks.upsert.mockImplementation(async (_key: string, value: unknown) => {
        mocks.value = value;
        // What the daemon's confirmed arm now remembers beside the value.
        record = {
          enabled: false,
          origin: 'settings',
          path: PATH,
          last_change: {
            via: 'settings',
            set_to: false,
            at: '2026-09-10T18:04:00+00:00',
            system_authenticated: true,
            user_action: true,
          },
        };
      });
      render(<PrivacyPanel />);
      await waitFor(() => screen.getByRole('switch', { name: /Privacy tiers/ }));

      await user.click(screen.getByRole('switch', { name: /Privacy tiers/ }));
      await user.type(screen.getByLabelText('Confirmation phrase'), DISABLE_PHRASE);
      await user.click(screen.getByRole('button', { name: /Turn off privacy tiers/ }));

      const strip = await screen.findByTestId('privacy-enforcement-off-strip');
      await waitFor(() =>
        expect(strip).toHaveTextContent(/turned off in Settings → App → Privacy/i)
      );
      expect(strip).not.toHaveTextContent(/outside the app/i);
      expect(strip).toHaveTextContent(PATH);
    });
  });

  /**
   * Vision round 8, V4-R7-2. The panel mounts with the App tab, and the switch was held unpainted
   * until the daemon answered, on every visit. The config cache already holds that answer (every
   * badge and the composer's off note paint from it), so the panel starts from it, and still reads
   * the daemon on mount and shows what that says.
   */
  describe('first paint from the config cache', () => {
    const hang = () => mocks.read.mockImplementation(() => new Promise(() => {}));

    it('draws the switch in the first render when the cache holds the answer', () => {
      mocks.config = { [PRIVACY_TIERS_KEY]: 'on' };
      hang();
      render(<PrivacyPanel />);
      const toggle = screen.getByRole('switch', { name: /Privacy tiers/ });
      expect(toggle).toBeChecked();
      expect(toggle).not.toHaveAttribute('data-pending');
      expect(screen.getByRole('region', { name: 'Privacy' })).not.toHaveAttribute('aria-busy');
    });

    it('draws a stored off, and the strip that says so, in the first render', () => {
      mocks.config = { [PRIVACY_TIERS_KEY]: 'off' };
      hang();
      render(<PrivacyPanel />);
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).not.toBeChecked();
      expect(screen.getByTestId('privacy-enforcement-off-strip')).toBeInTheDocument();
    });

    it('claims nothing while the cache is empty: the switch holds its place, unpainted', () => {
      mocks.config = {};
      hang();
      render(<PrivacyPanel />);
      expect(screen.queryByRole('switch', { name: /Privacy tiers/ })).toBeNull();
      expect(screen.queryByTestId('privacy-enforcement-off-strip')).toBeNull();
    });

    it('still reads the daemon and shows what it says when that differs from the cache', async () => {
      mocks.config = { [PRIVACY_TIERS_KEY]: 'on' };
      mocks.value = 'off';
      render(<PrivacyPanel />);
      expect(screen.getByRole('switch', { name: /Privacy tiers/ })).toBeChecked();
      await waitFor(() =>
        expect(screen.getByRole('switch', { name: /Privacy tiers/ })).not.toBeChecked()
      );
      expect(screen.getByTestId('privacy-enforcement-off-strip')).toBeInTheDocument();
    });
  });
});
