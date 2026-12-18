import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { MemoryRouter } from 'react-router-dom';
import type { ReactNode } from 'react';
import ScheduleDetailView from './ScheduleDetailView';
import { scheduleCopy } from './copy';
import { menuKeys } from '../../test/menuKeys';

const mocks = vi.hoisted(() => ({
  getScheduleSessions: vi.fn(),
  listSchedules: vi.fn(),
  runScheduleNow: vi.fn(),
  pauseSchedule: vi.fn(),
  unpauseSchedule: vi.fn(),
  killRunningJob: vi.fn(),
  deleteSchedule: vi.fn(),
  inspectRunningJob: vi.fn(),
  getSession: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
}));

vi.mock('../../schedule', () => ({
  ...mocks,
  updateSchedule: vi.fn(),
}));
vi.mock('../../toasts', () => mocks);
vi.mock('../../api', () => ({ getSession: mocks.getSession }));
vi.mock('../../utils/userAction', () => ({ userActionHeaders: async () => ({ proof: 'x' }) }));
// The session list is where a run's privacy tier comes from (its own endpoint
// carries none). `null` is "not fetched yet", as the real cache starts.
let cachedSessionList: Array<{ id: string; privacy_tier?: string }> | null = null;
vi.mock('../../utils/sessionListCache', () => ({
  getCachedSessionList: () => cachedSessionList,
  subscribeSessionList: () => () => {},
  preloadSessionList: () => {},
}));
vi.mock('../sessions/SessionHistoryView', () => ({
  default: ({ session }: { session: { id: string } }) => (
    <div data-testid="opened-run">{session.id}</div>
  ),
}));
vi.mock('./ScheduleModal', () => ({ ScheduleModal: () => null }));
vi.mock('../ui/scroll-area', () => ({
  ScrollArea: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));

const SCHEDULE_CSS = readFileSync(join(__dirname, 'schedule.css'), 'utf8');

const schedule = {
  id: 'daily-meditation',
  source: '/tmp/daily-meditation.yaml',
  cron: '0 0 3 * * *',
  last_run: null,
  currently_running: false,
  paused: false,
};

function renderDetails(onNavigateBack = vi.fn()) {
  return render(
    <MemoryRouter>
      <ScheduleDetailView scheduleId={schedule.id} onNavigateBack={onNavigateBack} />
    </MemoryRouter>
  );
}

/** Radix opens a dropdown on pointerdown, not click. */
function openBandMenu() {
  fireEvent.pointerDown(screen.getByRole('button', { name: 'More actions' }), {
    button: 0,
    ctrlKey: false,
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  cachedSessionList = null;
  mocks.listSchedules.mockResolvedValue([schedule]);
  mocks.getScheduleSessions.mockResolvedValue([]);
  mocks.pauseSchedule.mockResolvedValue(undefined);
  mocks.unpauseSchedule.mockResolvedValue(undefined);
  mocks.killRunningJob.mockResolvedValue(undefined);
});

describe('manual schedule run feedback', () => {
  it('announces a pending run without claiming success or submitting twice', async () => {
    let finish!: (id: string) => void;
    mocks.runScheduleNow.mockReturnValue(new Promise<string>((resolve) => (finish = resolve)));
    renderDetails();
    const run = await screen.findByRole('button', { name: 'Run now' });
    fireEvent.click(run);
    fireEvent.click(run);

    expect(mocks.runScheduleNow).toHaveBeenCalledTimes(1);
    expect(run).toBeDisabled();
    // Spec 3.10: the pending run is a status word in the band beside Run now,
    // not a note under an Actions section.
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent(scheduleCopy.detail.running);
    expect(screen.getByTestId('page-header')).toContainElement(status);
    expect(mocks.toastSuccess).not.toHaveBeenCalled();

    await act(async () => finish('finished-session'));
    await waitFor(() => expect(run).not.toBeDisabled());
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(mocks.getScheduleSessions).toHaveBeenCalledTimes(2);
  });

  it('clears pending feedback and allows a retry after a failed run', async () => {
    let fail!: (reason: Error) => void;
    mocks.runScheduleNow.mockReturnValue(new Promise<string>((_, reject) => (fail = reject)));
    renderDetails();
    const run = await screen.findByRole('button', { name: 'Run now' });
    fireEvent.click(run);
    expect(screen.getByRole('status')).toBeInTheDocument();

    await act(async () => fail(new Error('Provider unavailable')));
    await waitFor(() => expect(run).not.toBeDisabled());
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(mocks.toastError).toHaveBeenCalledWith(
      expect.objectContaining({ msg: 'Provider unavailable' })
    );
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });

  it('does not describe another pending action as a schedule run', async () => {
    let finish!: () => void;
    mocks.pauseSchedule.mockReturnValue(new Promise<void>((resolve) => (finish = resolve)));
    renderDetails();
    fireEvent.click(await screen.findByRole('button', { name: 'Pause' }));
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(mocks.runScheduleNow).not.toHaveBeenCalled();
    await act(async () => finish());
  });
});

/**
 * Keyboard focus survives a toggle in the band (vision round 2, V3-R2-1).
 *
 * The band's one Pause, Resume or Stop control was `disabled` while its request ran, and
 * Chromium hands focus to <body> the moment a focused button turns `disabled`: a keyboard user
 * lost their place after every toggle (measured: `document.activeElement` was BODY after Enter on
 * Resume, and after Enter on Pause). jsdom never moves focus off a disabled button, so
 * `scheduleFocus.browser.test.tsx` holds the real-engine half; what jsdom CAN pin is the cause
 * (the control is not `disabled` while busy, it says `aria-disabled` and `aria-busy`, and a
 * second press starts nothing) and the node identity (Pause, Resume and Stop are ONE element,
 * so focus has nowhere to fall from).
 */
describe('the band keeps keyboard focus through a toggle', () => {
  it('holds Pause, then Resume, in one focused control while each request is out', async () => {
    let finishPause!: () => void;
    let finishResume!: () => void;
    mocks.pauseSchedule.mockReturnValueOnce(
      new Promise<void>((resolve) => (finishPause = resolve))
    );
    mocks.unpauseSchedule.mockReturnValueOnce(
      new Promise<void>((resolve) => (finishResume = resolve))
    );
    const user = userEvent.setup();
    renderDetails();

    const toggle = await screen.findByRole('button', { name: scheduleCopy.pause });
    toggle.focus();
    await user.keyboard('{Enter}');

    expect(toggle).toHaveFocus();
    expect(toggle).not.toHaveAttribute('disabled');
    expect(toggle).toHaveAttribute('aria-disabled', 'true');
    expect(toggle).toHaveAttribute('aria-busy', 'true');
    expect(toggle).toHaveClass('br-action-busy');
    // A second press while the request is out starts nothing.
    await user.keyboard('{Enter}');
    expect(mocks.pauseSchedule).toHaveBeenCalledTimes(1);

    mocks.listSchedules.mockResolvedValue([{ ...schedule, paused: true }]);
    await act(async () => finishPause());
    const resume = await screen.findByRole('button', { name: scheduleCopy.resume });
    expect(resume).toBe(toggle);
    expect(resume).toHaveFocus();
    expect(resume).not.toHaveAttribute('aria-disabled');
    expect(resume).not.toHaveAttribute('aria-busy');
    expect(resume).not.toHaveClass('br-action-busy');

    // And back: Resume is the same control, busy and focused, then Pause again.
    await user.keyboard('{Enter}');
    expect(resume).toHaveFocus();
    expect(resume).not.toHaveAttribute('disabled');
    expect(resume).toHaveAttribute('aria-busy', 'true');
    expect(mocks.unpauseSchedule).toHaveBeenCalledTimes(1);

    mocks.listSchedules.mockResolvedValue([schedule]);
    await act(async () => finishResume());
    const again = await screen.findByRole('button', { name: scheduleCopy.pause });
    expect(again).toBe(toggle);
    expect(again).toHaveFocus();
  });

  it('holds Stop, then Pause, in the same focused control when a run is stopped', async () => {
    let finishKill!: () => void;
    mocks.killRunningJob.mockReturnValueOnce(
      new Promise<void>((resolve) => (finishKill = resolve))
    );
    mocks.listSchedules.mockResolvedValue([{ ...schedule, currently_running: true }]);
    const user = userEvent.setup();
    renderDetails();

    const stop = await screen.findByRole('button', { name: scheduleCopy.stopRun });
    stop.focus();
    await user.keyboard('{Enter}');

    expect(stop).toHaveFocus();
    expect(stop).not.toHaveAttribute('disabled');
    expect(stop).toHaveAttribute('aria-busy', 'true');
    await user.keyboard('{Enter}');
    expect(mocks.killRunningJob).toHaveBeenCalledTimes(1);

    mocks.listSchedules.mockResolvedValue([schedule]);
    await act(async () => finishKill());
    const pause = await screen.findByRole('button', { name: scheduleCopy.pause });
    expect(pause).toBe(stop);
    expect(pause).toHaveFocus();
  });
});

/**
 * A run's glyph must not call a private run Public.
 *
 * `GET /schedule/{id}/sessions` lists a schedule's private runs to the desktop
 * (it sends the proof) but its rows carry no `privacy_tier`, and until
 * 2026-09-14 the row passed the glyph no tier at all — which the glyph drew as
 * `data-privacy="public"` on every run. The tier now comes from the session
 * list; a run that list does not carry is drawn as not yet known.
 */
describe('a run’s privacy glyph', () => {
  const glyphFor = async (runName: string) => {
    const row = (await screen.findByRole('button', { name: `Open run ${runName}` })) as HTMLElement;
    const glyph = row.querySelector('[data-testid="chat-kind-icon"]');
    expect(glyph).not.toBeNull();
    return glyph as HTMLElement;
  };

  it('marks a private run private and a public run public, from the session list', async () => {
    cachedSessionList = [
      { id: 'run-private', privacy_tier: 'private' },
      { id: 'run-public', privacy_tier: 'public' },
    ];
    mocks.getScheduleSessions.mockResolvedValue([
      { id: 'run-private', name: 'Nightly cohort pull', messageCount: 4 },
      { id: 'run-public', name: 'Nightly news digest', messageCount: 2 },
    ]);
    renderDetails();

    const privateGlyph = await glyphFor('Nightly cohort pull');
    expect(privateGlyph).toHaveAttribute('data-chat-kind', 'scheduled');
    expect(privateGlyph).toHaveAttribute('data-privacy', 'private');
    expect(privateGlyph.getAttribute('aria-label')).toBe('Scheduled run, private');
    // The button's own label hides the glyph's, so the row says it as its description.
    expect(privateGlyph.closest('button')).toHaveAttribute(
      'aria-description',
      'Scheduled run, private'
    );
    expect(await glyphFor('Nightly news digest')).toHaveAttribute('data-privacy', 'public');
  });

  it('draws a run the session list does not carry as not yet known, never public', async () => {
    cachedSessionList = [];
    mocks.getScheduleSessions.mockResolvedValue([
      { id: 'run-unlisted', name: 'Run with no messages yet', messageCount: 0 },
    ]);
    renderDetails();

    const glyph = await glyphFor('Run with no messages yet');
    expect(glyph).not.toHaveAttribute('data-privacy', 'public');
    expect(glyph).toHaveAttribute('data-privacy', 'unknown');
  });
});

describe('names, not ids (principle 10)', () => {
  const monoAncestor = (element: HTMLElement | null): boolean => {
    for (let node = element; node; node = node.parentElement) {
      if (node.classList?.contains('font-mono')) return true;
    }
    return false;
  };

  /**
   * An unnamed run has no name to show, so its id is its name, printed ONCE and
   * in the data face. The working directory is a path: it is not a row line.
   */
  it('names an unnamed run by its id once, in mono, and leaves the path off the row', async () => {
    mocks.getScheduleSessions.mockResolvedValue([
      { id: 'sess-20260902-7f3', name: null, workingDir: '/tmp/work', messageCount: 2 },
    ]);
    renderDetails();

    const rendered = await screen.findAllByText('sess-20260902-7f3');
    expect(rendered).toHaveLength(1);
    expect(monoAncestor(rendered[0] as HTMLElement)).toBe(true);
    expect(screen.queryByText('/tmp/work')).toBeNull();
  });

  /** Run rows are sans tabular: date, message count and tokens. */
  it('says a run’s facts in the sans face with tabular figures', async () => {
    mocks.getScheduleSessions.mockResolvedValue([
      {
        id: 'run-1',
        name: 'Nightly cohort pull',
        createdAt: '2026-10-07T21:00:00Z',
        messageCount: 4,
      },
    ]);
    renderDetails();

    const meta = (await screen.findByText('4 messages')).parentElement as HTMLElement;
    expect(meta).toHaveClass('tabular-nums');
    expect(meta).toHaveTextContent(/ · 4 messages$/);
    expect(monoAncestor(meta)).toBe(false);
  });

  /**
   * The running chat used to be its session id in mono on a definition row.
   * Now it is a button that opens that chat (spec 3.10, "an Open chat button").
   */
  it('opens the running chat instead of printing its id', async () => {
    mocks.listSchedules.mockResolvedValue([
      { ...schedule, currently_running: true, current_session_id: 'sess-running-1' },
    ]);
    mocks.getSession.mockResolvedValue({ data: { id: 'sess-running-1' } });
    renderDetails();

    fireEvent.click(await screen.findByRole('button', { name: scheduleCopy.detail.openChat }));
    expect(await screen.findByTestId('opened-run')).toHaveTextContent('sess-running-1');
    expect(mocks.getSession).toHaveBeenCalledWith(
      expect.objectContaining({ path: { session_id: 'sess-running-1' }, headers: { proof: 'x' } })
    );
  });
});

/**
 * The flat rebuild (astryx §4.5). Each assertion below names a shape the view
 * used to have and no longer may.
 */
describe('the detail view is rows and hairlines, not boxes', () => {
  const SOURCE = readFileSync(join(__dirname, 'ScheduleDetailView.tsx'), 'utf8');
  /**
   * Comments stripped, for the reason `settingsVocabulary.test.ts` records for
   * its own banned-class rule: prose explaining why a construction is gone is
   * not a use of it. The docblock below names `<Card>` and `h-screen` on
   * purpose — that history is the point of the docblock — and a raw substring
   * search over the file would read those two words as the defect.
   */
  const CODE = SOURCE.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');

  /**
   * ⚠ Asserted at the SOURCE, and it has to be. jsdom has no layout engine and
   * never runs Tailwind, so a card and a bare div render identically here —
   * the box is only real in a browser against the built stylesheet.
   */
  it('mounts no Card, and sizes itself from its parent rather than the viewport', () => {
    expect(CODE).not.toMatch(/from '\.\.\/ui\/card'/);
    expect(CODE).not.toContain('<Card');
    // `h-screen` is the anti-pattern MainPanelLayout's own comment warns about:
    // it forces viewport height regardless of the parent, which breaks the view
    // inside an embedded pane.
    expect(CODE).not.toContain('h-screen');
    expect(CODE).toMatch(/<MainPanelLayout\b[^>]*>/);
  });

  it('renders the facts by name as a static list of definition rows', async () => {
    renderDetails();

    for (const label of ['Runs', 'Workflow', 'Last run']) {
      expect(await screen.findByText(label)).toBeInTheDocument();
    }
    // Names, never ids (principle 10): no raw cron row and no Id row; the
    // workflow is its file name, the full path one hover away.
    expect(screen.queryByText('Cron')).toBeNull();
    expect(screen.queryByText('Id')).toBeNull();
    const workflowRow = screen.getByText('Workflow').closest('.br-schedule-fact');
    expect(workflowRow).not.toBeNull();
    expect(workflowRow).toHaveTextContent('daily-meditation.yaml');
    expect(workflowRow).not.toHaveTextContent('/tmp/');
    // The cron reads as a phrase with its frequency, never "At 03:00 AM" (V3-15).
    expect(screen.getByText('Every day at 3:00 AM')).toBeInTheDocument();
    // One hover away: the raw cron in the code face AND size, and the workflow's path, which
    // says where the file lives, in sans from `~` (design.md D-42). jsdom opens no tooltip, so
    // the source is what is read.
    expect(CODE).toContain('<span className="font-mono text-code">{scheduleDetails.cron}</span>');
    expect(CODE).toContain('tooltip={tildePath(scheduleDetails.source, homeFolder())}');
    expect(CODE).not.toMatch(/className="font-mono">/);
  });

  /**
   * A failing job's last error says its first sentence on the row and folds the rest (owner,
   * 2026-11-13): a provider's multi-line answer used to fill the facts card with red text. The
   * first sentence stays in view, because an error is never folded away entirely.
   */
  it('shows the first sentence of a long last error and folds the whole message', async () => {
    const lastError =
      'The provider refused the request. It answered 400 with {"error":{"message":"model not ' +
      'found","type":"invalid_request_error"}}\n  at run_job (scheduler.rs:812)';
    mocks.listSchedules.mockResolvedValue([{ ...schedule, last_error: lastError }]);
    const user = userEvent.setup();
    renderDetails();

    const row = (await screen.findByText(scheduleCopy.detail.lastError)).closest(
      '.br-schedule-fact'
    ) as HTMLElement;
    expect(row).toHaveTextContent('The provider refused the request.');
    expect(row).not.toHaveTextContent('invalid_request_error');
    expect(screen.getByText('The provider refused the request.')).toHaveClass('text-text-danger');

    await user.click(screen.getByRole('button', { name: scheduleCopy.detail.fullError }));
    // The whole message, with a Copy action, one press away.
    expect(row).toHaveTextContent('invalid_request_error');
    expect(row).toHaveTextContent('scheduler.rs:812');
    expect(screen.getByRole('button', { name: /Copy last error/ })).toBeInTheDocument();
  });

  it('says a one-sentence last error whole, with nothing to unfold', async () => {
    mocks.listSchedules.mockResolvedValue([
      { ...schedule, last_error: 'No provider is configured for this schedule.' },
    ]);
    renderDetails();

    expect(
      await screen.findByText('No provider is configured for this schedule.')
    ).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: scheduleCopy.detail.fullError })).toBeNull();
  });

  /**
   * V3-14. A fact is not a control: it took the shared settings row's hover wash although a
   * press did nothing. The facts are `.br-schedule-fact`, which has no hover and no focus edge.
   */
  it('draws the facts without a row’s hover and focus recipe', async () => {
    renderDetails();

    await screen.findByText('Workflow');
    const facts = document.querySelector('.br-schedule-facts');
    expect(facts).not.toBeNull();
    expect(facts!.querySelectorAll('.br-schedule-fact').length).toBeGreaterThanOrEqual(3);
    expect(facts!.querySelector('.biorouter-settings-row, .biorouter-list-row')).toBeNull();
    // The css the class is drawn from names no hover (jsdom has no :hover, so the source it is).
    expect(SCHEDULE_CSS).not.toMatch(/\.br-schedule-fact[^{]*:(hover|focus)/);
  });

  /** V3-13. The section label sits on the rows' own content edge, 12px in. */
  it('insets the Recent runs label to the run rows’ content edge', async () => {
    mocks.getScheduleSessions.mockResolvedValue([
      { id: 'run-1', name: 'Scheduled job: daily-meditation', createdAt: '2026-06-17T10:00:00Z' },
    ]);
    renderDetails();

    const label = await screen.findByRole('heading', { level: 2, name: 'Recent runs' });
    expect(label.parentElement).toHaveClass('br-schedule-section-label');
    expect(SCHEDULE_CSS).toMatch(/\.br-schedule-section-label\s*\{[^}]*padding-inline:\s*12px/);
  });

  /**
   * V3-14. Every run of a schedule is named "Scheduled job: {id}" by the daemon, so ten rows
   * repeated one primary line and hid the date on the second. A run is told apart by when it
   * ran: the date leads, the counts follow.
   */
  describe('a run row', () => {
    const generic = 'Scheduled job: daily-meditation';

    it('leads with when the run ran when its name only names the schedule', async () => {
      mocks.getScheduleSessions.mockResolvedValue([
        {
          id: 'run-1',
          name: generic,
          createdAt: '2026-06-17T10:00:00Z',
          messageCount: 48,
          totalTokens: 400418,
        },
        { id: 'run-2', name: generic, createdAt: '2026-06-16T10:00:00Z', messageCount: 30 },
      ]);
      renderDetails();

      const rows = await screen.findAllByRole('button', { name: /^Open run / });
      expect(rows).toHaveLength(2);
      // The schedule's name is not repeated down the list…
      expect(screen.queryByText(generic)).toBeNull();
      // …line 1 is the date and time, line 2 the counts (no date repeated there).
      const first = rows[0];
      const lines = first.querySelectorAll('.block');
      expect(lines[0].textContent).toMatch(/^[A-Z][a-z]{2} \d{1,2}, \d{1,2}:\d{2} [AP]M$/);
      expect(lines[1].textContent).toMatch(/^48 messages/);
      expect(lines[1].textContent).not.toMatch(/[AP]M/);
      // …and the buttons are told apart by that date, not by one repeated name.
      expect(rows[0].getAttribute('aria-label')).not.toBe(rows[1].getAttribute('aria-label'));
    });

    it('keeps a name of its own as line 1 and moves the time to line 2', async () => {
      mocks.getScheduleSessions.mockResolvedValue([
        {
          id: 'run-1',
          name: 'Cohort pull for Dr. Lee',
          createdAt: '2026-06-17T10:00:00Z',
          messageCount: 4,
        },
      ]);
      renderDetails();

      const row = await screen.findByRole('button', { name: 'Open run Cohort pull for Dr. Lee' });
      const lines = row.querySelectorAll('.block');
      expect(lines[0]).toHaveTextContent('Cohort pull for Dr. Lee');
      expect(lines[1].textContent).toMatch(/[AP]M · 4 messages$/);
    });
  });

  it('puts back, the name and the status in the band, with Run now as its one accent', async () => {
    const onBack = vi.fn();
    renderDetails(onBack);

    const band = screen.getByTestId('page-header');
    expect(
      await screen.findByRole('heading', { level: 1, name: 'Daily Meditation' })
    ).toBeInTheDocument();
    expect(band).toHaveTextContent('Scheduled');
    fireEvent.click(screen.getByRole('button', { name: scheduleCopy.detail.back }));
    expect(onBack).toHaveBeenCalledTimes(1);
    // The old Actions section and its notes are gone.
    expect(screen.queryByText('Actions')).toBeNull();
  });

  it('says a paused schedule is paused as text, never as a filled pill', async () => {
    mocks.listSchedules.mockResolvedValue([{ ...schedule, paused: true }]);
    renderDetails();

    const paused = await screen.findByText('Paused');
    for (let node: HTMLElement | null = paused; node; node = node.parentElement) {
      expect(node.className).not.toMatch(/bg-background-\w+\/\d/);
      if (node.classList.contains('biorouter-page-header')) break;
    }
    // The hue is carried by a dot beside the word, the §3.4 idiom.
    expect(paused.querySelector('[data-slot="status-dot"]')).toHaveAttribute('data-tone', 'idle');
  });

  /**
   * Spec 3.10: the three notes are deleted. The status says Paused; Resume's
   * tooltip says what it does; nothing explains the state in prose.
   */
  it('explains the paused state through Resume, not a note', async () => {
    mocks.listSchedules.mockResolvedValue([{ ...schedule, paused: true }]);
    renderDetails();

    expect(await screen.findByRole('button', { name: scheduleCopy.resume })).toBeInTheDocument();
    expect(screen.queryByText(/will not run automatically/)).toBeNull();
  });

  it('deletes from the band menu after confirming, then goes back', async () => {
    mocks.deleteSchedule.mockResolvedValue(undefined);
    const onBack = vi.fn();
    renderDetails(onBack);

    await screen.findByRole('heading', { level: 1, name: 'Daily Meditation' });
    openBandMenu();
    fireEvent.click(await screen.findByRole('menuitem', { name: scheduleCopy.delete }));
    expect(screen.getByRole('dialog')).toHaveTextContent(/leaves its workflow in place/);
    fireEvent.click(screen.getByRole('button', { name: scheduleCopy.deleteConfirm }));

    await waitFor(() => expect(mocks.deleteSchedule).toHaveBeenCalledWith('daily-meditation'));
    await waitFor(() => expect(onBack).toHaveBeenCalledTimes(1));
  });

  /**
   * ⚠ The one state a sandbox cannot be put into: `currently_running` is
   * reconciled against a live process, so a daemon started against a JSON that
   * claims a run is in flight clears the flag before the interface sees it
   * (measured). The branch is exercised here or nowhere.
   */
  it('replaces the idle actions with the run’s own while a run is in flight', async () => {
    mocks.listSchedules.mockResolvedValue([{ ...schedule, currently_running: true }]);
    renderDetails();

    expect(await screen.findByRole('button', { name: scheduleCopy.stopRun })).toBeInTheDocument();
    const runNow = screen.getByRole('button', { name: scheduleCopy.runNow });
    expect(runNow).toBeDisabled();
    // A disabled control still says why, without a hover.
    expect(runNow.parentElement).toHaveAccessibleDescription(scheduleCopy.detail.availableAfterRun);
    // Pause is replaced by Stop, not left greyed out.
    expect(screen.queryByRole('button', { name: scheduleCopy.pause })).not.toBeInTheDocument();

    openBandMenu();
    expect(await screen.findByRole('menuitem', { name: scheduleCopy.inspectRun })).toBeEnabled();
    expect(screen.getByRole('menuitem', { name: scheduleCopy.edit })).toHaveAttribute(
      'aria-disabled',
      'true'
    );
    expect(menuKeys(screen.getByRole('menu'))).toEqual([
      [scheduleCopy.inspectRun, 'V'],
      [scheduleCopy.edit, 'E'],
      [scheduleCopy.delete, 'Backspace'],
    ]);

    // No prose explains the state: the status says Running.
    expect(screen.queryByText(/This schedule is running/)).not.toBeInTheDocument();
  });
});

describe('a schedule that is gone', () => {
  it('says so in an empty state, with the band naming the place and two ways back', async () => {
    mocks.listSchedules.mockResolvedValue([]);
    const onNavigateBack = vi.fn();
    renderDetails(onNavigateBack);

    // The empty state names the problem; the band names where the person is, so the same words
    // are not said twice a few pixels apart.
    expect(await screen.findByText(scheduleCopy.detail.notFoundTitle)).toBeInTheDocument();
    expect(screen.getAllByText(scheduleCopy.detail.notFoundTitle)).toHaveLength(1);
    expect(screen.getByRole('heading', { level: 1, name: scheduleCopy.title })).toBeInTheDocument();
    expect(screen.getByText(scheduleCopy.detail.notFoundDescription)).toBeInTheDocument();

    // Two ways back: the band's arrow, and the empty state's link.
    const ways = screen.getAllByRole('button', { name: scheduleCopy.detail.back });
    expect(ways).toHaveLength(2);
    fireEvent.click(ways[1]);
    expect(onNavigateBack).toHaveBeenCalled();
  });
});
