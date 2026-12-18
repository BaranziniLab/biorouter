import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ActivityWindow, DailyActivity, UsageReportRow } from '../../api';
import { expectedHeatmapWeeks } from '../../utils/usageStats';
import { homeUsageCopy as copy } from '../usage/copy';
import { HOME_USAGE_RANGE_STORAGE_KEY, HomeUsageCard, HomeUsageCardLoading } from './HomeUsageCard';
import { resetHeatmapRevealForTests } from './UsageHeatmap';

const mocks = vi.hoisted(() => ({
  getUsageReport: vi.fn(),
  isBrowserSurface: vi.fn(() => false),
}));

vi.mock('../../api', () => ({ getUsageReport: mocks.getUsageReport }));
vi.mock('../../utils/userAction', () => ({ userActionHeaders: async () => ({}) }));
vi.mock('../../utils/surface', () => ({ isBrowserSurface: mocks.isBrowserSurface }));
// The report dialog is its own component with its own tests (usage/report/CostReport.test.tsx).
vi.mock('../usage/report/CostReportDialog', () => ({
  CostReportDialog: (props: {
    open: boolean;
    showCosts: boolean;
    initialPeriod: string;
    initialCustom?: { from: string; to: string };
  }) =>
    props.open ? (
      <div
        data-testid="cost-report-dialog"
        data-show-costs={String(props.showCosts)}
        data-period={props.initialPeriod}
        data-from={props.initialCustom?.from}
        data-to={props.initialCustom?.to}
      />
    ) : null,
}));
vi.mock('../settings/models/predefinedModelsUtils', () => ({
  getModelDisplayName: (id: string) => (id === 'gpt-5.6-sol' ? 'GPT-5.6 Sol' : id),
}));

const day = (
  date: string,
  { sessions = 1, tokens = 1000, messages = 4, tokensComplete = true } = {}
): DailyActivity => ({
  date,
  sessions,
  tokens,
  tokensComplete,
  inputTokens: 0,
  outputTokens: 0,
  messages,
  level: 2,
});

function windowOf(overrides: Partial<ActivityWindow> = {}): ActivityWindow {
  return {
    start: '2025-10-04',
    end: '2026-10-09',
    maxSessions: 3,
    maxTokens: 1000,
    tokensComplete: true,
    currentStreak: 3,
    longestStreak: 5,
    days: [
      day('2026-01-15', { sessions: 10, tokens: 2_000_000, messages: 100 }),
      day('2026-09-20', { sessions: 2, tokens: 30_000, messages: 20 }),
      day('2026-10-07', { sessions: 1, tokens: 1_000, messages: 5 }),
      day('2026-10-08', { sessions: 1, tokens: 1_000, messages: 5 }),
      day('2026-10-09', { sessions: 1, tokens: 1_000, messages: 5 }),
    ],
    ...overrides,
  };
}

const report = (modelId: string | null, totalTokens: number, turns = 1): UsageReportRow => ({
  date: null,
  modelId,
  provider: modelId ? 'versa_azure' : null,
  inputTokens: totalTokens,
  outputTokens: 0,
  totalTokens,
  cacheReadTokens: 0,
  cacheCreationTokens: 0,
  turns,
  cost: null,
  hasUnpriced: false,
  costExcludesCache: false,
});

const tiles = () => screen.getByTestId('home-usage-tiles');
const figure = (label: string) => {
  const term = within(tiles())
    .getAllByRole('term')
    .find((t) => t.querySelector('.br-stat-label-text')?.textContent === label);
  if (!term) throw new Error(`no tile labelled ${label}`);
  return term.nextElementSibling as HTMLElement;
};

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  resetHeatmapRevealForTests();
  mocks.isBrowserSurface.mockReturnValue(false);
  mocks.getUsageReport.mockResolvedValue({
    data: { rows: [report('gpt-5.6-sol', 900), report('claude-opus', 100)] },
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('HomeUsageCard', () => {
  it('is one labelled region: underline tabs, a range control, six tiles, the grid', async () => {
    render(<HomeUsageCard window={windowOf()} />);

    const card = screen.getByRole('region', { name: copy.region });
    const tablist = within(card).getByRole('tablist', { name: copy.tabsLabel });
    expect(
      within(tablist)
        .getAllByRole('tab')
        .map((tab) => tab.textContent)
    ).toEqual(['Overview', 'Models']);
    expect(within(tablist).getByRole('tab', { name: 'Overview' })).toHaveAttribute(
      'aria-selected',
      'true'
    );

    const range = within(card).getByRole('radiogroup', { name: copy.rangeLabel });
    const radios = within(range).getAllByRole('radio');
    expect(radios.map((radio) => radio.getAttribute('aria-label'))).toEqual([
      'Last year',
      'Last 30 days',
      'Last 7 days',
    ]);
    expect(radios.map((radio) => radio.textContent)).toEqual(['1y', '30d', '7d']);
    expect(within(range).getByRole('radio', { name: 'Last year' })).toHaveAttribute(
      'aria-checked',
      'true'
    );

    expect(
      within(tiles())
        .getAllByRole('term')
        .map((term) => term.querySelector('.br-stat-label-text')?.textContent)
    ).toEqual(['Chats', 'Messages', 'Tokens', 'Active days', 'Streak', 'Favorite model']);
    expect(within(card).getByRole('grid', { name: 'Daily usage heatmap' })).toBeInTheDocument();
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.6 Sol'));
  });

  it('is a filled surface, so the controls inside it step off the card’s own ground', () => {
    // `.br-fill-surface` is what gives the range control's track `--br-track-ground` (one step
    // deeper than the card). The card used to restate that with a rule of its own.
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByTestId('home-usage-card')).toHaveClass('br-usage-card', 'br-fill-surface');
  });

  it('says nothing in paragraphs: no live region, no caps, no 17px heading', async () => {
    const { container } = render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.6 Sol'));
    expect(screen.queryByRole('status')).toBeNull();
    expect(container.querySelector('.text-caps, .text-subheading, h2, p')).toBeNull();
  });

  it('shows the year by default and moves the tiles, not the heatmap, with the range', async () => {
    const user = userEvent.setup();
    render(<HomeUsageCard window={windowOf()} />);

    expect(figure('Chats')).toHaveTextContent('15');
    expect(figure('Messages')).toHaveTextContent('135');
    expect(figure('Tokens')).toHaveTextContent('2M');
    expect(figure('Active days')).toHaveTextContent('5/365');
    const cellsBefore = screen.getAllByRole('gridcell').length;

    await user.click(screen.getByRole('radio', { name: 'Last 30 days' }));
    expect(figure('Chats')).toHaveTextContent('5');
    expect(figure('Tokens')).toHaveTextContent('33K');
    expect(figure('Active days')).toHaveTextContent('4/30');
    // A range switch is a change the person made: the figures fade in.
    expect(figure('Chats')).toHaveAttribute('data-animate');

    await user.click(screen.getByRole('radio', { name: 'Last 7 days' }));
    expect(figure('Chats')).toHaveTextContent('3');
    expect(figure('Active days')).toHaveTextContent('3/7');

    expect(screen.getAllByRole('gridcell')).toHaveLength(cellsBefore);
    // The report is asked for each range, from that range's first day.
    await waitFor(() => expect(mocks.getUsageReport).toHaveBeenCalledTimes(3));
    expect(mocks.getUsageReport.mock.calls[2][0]).toMatchObject({
      query: {
        from: Math.floor(new Date(2026, 9, 3).getTime() / 1000),
        group: 'model',
      },
    });
  });

  it('adds no Tab stop for a panel: the InfoTips and the grid are the stops', () => {
    render(<HomeUsageCard window={windowOf()} />);
    // Radix makes a tabpanel a stop; one with nothing to scroll and no ring is a
    // keyboard dead end.
    expect(screen.getByRole('tabpanel')).toHaveAttribute('tabindex', '-1');
  });

  it('mounts at rest: the first figures do not fade in', () => {
    render(<HomeUsageCard window={windowOf()} />);
    expect(figure('Chats')).not.toHaveAttribute('data-animate');
  });

  it('remembers the range per viewer, and survives storage that throws', async () => {
    const user = userEvent.setup();
    const first = render(<HomeUsageCard window={windowOf()} />);
    await user.click(screen.getByRole('radio', { name: 'Last 7 days' }));
    expect(localStorage.getItem(HOME_USAGE_RANGE_STORAGE_KEY)).toBe('7d');
    first.unmount();

    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('radio', { name: 'Last 7 days' })).toHaveAttribute(
      'aria-checked',
      'true'
    );
  });

  it('falls back to the year when storage throws or holds a stranger', () => {
    localStorage.setItem(HOME_USAGE_RANGE_STORAGE_KEY, 'all');
    const { unmount } = render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('radio', { name: 'Last year' })).toHaveAttribute(
      'aria-checked',
      'true'
    );
    unmount();

    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('radio', { name: 'Last year' })).toHaveAttribute(
      'aria-checked',
      'true'
    );
  });

  it('explains a lower-bound token total only when the range has an incomplete day', async () => {
    const user = userEvent.setup();
    render(
      <HomeUsageCard
        window={windowOf({
          days: [
            day('2026-01-15', { tokens: 500, tokensComplete: false }),
            day('2026-10-09', { tokens: 1_000 }),
          ],
        })}
      />
    );
    const tip = screen.getByRole('button', { name: 'About Tokens' });
    expect(tip).toHaveAccessibleDescription(copy.tokensPartialHelp);

    await user.click(screen.getByRole('radio', { name: 'Last 7 days' }));
    expect(screen.queryByRole('button', { name: 'About Tokens' })).toBeNull();
  });

  it('says Unavailable, not 0, over a range with no trustworthy total', () => {
    render(
      <HomeUsageCard
        window={windowOf({ days: [day('2026-10-09', { tokens: 0, tokensComplete: false })] })}
      />
    );
    expect(figure('Tokens')).toHaveTextContent(copy.tokensUnavailable);
    expect(screen.getByRole('button', { name: 'About Tokens' })).toHaveAccessibleDescription(
      copy.tokensUnavailableHelp
    );
  });

  it('keeps the explanations of Messages and Streak behind InfoTips', () => {
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('button', { name: 'About Messages' })).toHaveAccessibleDescription(
      copy.messagesHelp
    );
    expect(screen.getByRole('button', { name: 'About Streak' })).toHaveAccessibleDescription(
      'Longest in the last year: 5 days.'
    );
    expect(figure('Streak')).toHaveTextContent('3days');
  });

  it('ends on one footnote line: the streak and the legend', () => {
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByTestId('home-usage-streak')).toHaveTextContent(
      '3 day streak · longest 5 days'
    );
    expect(screen.getByText('Less')).toBeInTheDocument();
    expect(screen.getByText('More')).toBeInTheDocument();
  });

  it('leads every streak footnote with the 12px ring glyph, hidden from assistive tech', () => {
    const lead = () => screen.getByTestId('home-usage-streak').firstElementChild;
    const { unmount } = render(<HomeUsageCard window={windowOf()} />);
    // Running: the cells' own ring, the key to them.
    expect(lead()).toHaveAttribute('data-streak', 'true');
    expect(lead()).toHaveAttribute('aria-hidden', 'true');
    expect(lead()?.tagName).toBe('I');
    unmount();

    // None running: still led by the ring, muted, and the words are the longest only.
    render(<HomeUsageCard window={windowOf({ currentStreak: 0, longestStreak: 16 })} />);
    expect(lead()).toHaveAttribute('data-streak', 'past');
    expect(lead()).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByTestId('home-usage-streak')).toHaveTextContent('Longest streak 16 days');
    // The glyph adds no words to the accessible text.
    expect(screen.getByTestId('home-usage-streak').textContent).toBe('Longest streak 16 days');
  });

  it('drops the streak words when there has never been one', () => {
    render(<HomeUsageCard window={windowOf({ currentStreak: 0, longestStreak: 0 })} />);
    expect(screen.queryByTestId('home-usage-streak')).toBeNull();
  });

  it('lists the top three models and Other on the Models tab, with the scope in a tip', async () => {
    const user = userEvent.setup();
    mocks.getUsageReport.mockResolvedValue({
      data: {
        rows: [
          report('gpt-5.6-sol', 500),
          report('b', 200),
          report('c', 150),
          report('d', 100),
          report('e', 50),
        ],
      },
    });
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('button', { name: 'About Models' })).toHaveAccessibleDescription(
      copy.modelsHelp
    );

    await user.click(screen.getByRole('tab', { name: 'Models' }));
    const rows = await screen.findAllByTestId('home-usage-model');
    expect(rows.map((row) => row.firstElementChild?.textContent)).toEqual([
      'GPT-5.6 Sol',
      'b',
      'c',
      'Other',
    ]);
    expect(rows[0]).toHaveTextContent('50%');
    expect(rows[0].firstElementChild).toHaveAttribute('title', 'versa_azure/gpt-5.6-sol');
    expect(rows[3]).toHaveTextContent('15%');
    // The heatmap stays on both tabs.
    expect(screen.getByRole('grid', { name: 'Daily usage heatmap' })).toBeInTheDocument();
  });

  /**
   * V1-M7: the tile and the rows say a model's name the way the composer's
   * model chip does (the date stamp off), with `provider/modelId` behind it.
   */
  it('names models as the composer chip does, with the full id in the tooltip', async () => {
    const user = userEvent.setup();
    mocks.getUsageReport.mockResolvedValue({
      data: {
        rows: [report('gpt-5.5-2026-04-24', 900), report('claude-3-5-sonnet-20241022', 100)],
      },
    });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.5'));
    expect(figure('Favorite model')).not.toHaveTextContent('2026');
    expect(figure('Favorite model').querySelector('.br-stat-figure')).toHaveAttribute(
      'title',
      'versa_azure/gpt-5.5-2026-04-24'
    );

    await user.click(screen.getByRole('tab', { name: 'Models' }));
    const rows = await screen.findAllByTestId('home-usage-model');
    expect(rows.map((row) => row.firstElementChild?.textContent)).toEqual([
      'GPT-5.5',
      'Claude 3.5 Sonnet',
    ]);
    expect(rows[1].firstElementChild).toHaveAttribute(
      'title',
      'versa_azure/claude-3-5-sonnet-20241022'
    );
  });

  it('tells apart rows that would read the same name', async () => {
    const user = userEvent.setup();
    mocks.getUsageReport.mockResolvedValue({
      data: {
        rows: [
          report('gpt-5.5-2026-04-24', 500),
          report('gpt-5.5-2026-07-09', 300),
          { ...report('openai/gpt-5.5', 200), provider: 'openrouter' },
        ],
      },
    });
    render(<HomeUsageCard window={windowOf()} />);
    await user.click(screen.getByRole('tab', { name: 'Models' }));
    const rows = await screen.findAllByTestId('home-usage-model');
    // Two snapshots from one provider add their ids; the one other provider adds its name.
    expect(rows.map((row) => row.firstElementChild?.textContent)).toEqual([
      'GPT-5.5 · versa_azure · gpt-5.5-2026-04-24',
      'GPT-5.5 · versa_azure · gpt-5.5-2026-07-09',
      'GPT-5.5 · openrouter',
    ]);
  });

  /**
   * V1-M7: "Unknown model 743.8M 89%" led the Models tab while Overview's
   * Favorite model skipped it. Both now agree on the top row; usage without a
   * model name trails, muted, with no bar or share and an InfoTip.
   */
  it('agrees with Favorite model about the top row, and puts unrecorded usage last', async () => {
    const user = userEvent.setup();
    mocks.getUsageReport.mockResolvedValue({
      data: { rows: [report(null, 7_438), report('gpt-5.6-sol', 545), report('claude-opus', 227)] },
    });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.6 Sol'));

    await user.click(screen.getByRole('tab', { name: 'Models' }));
    const rows = await screen.findAllByTestId('home-usage-model');
    expect(rows.map((row) => row.querySelector('.br-usage-model-name')?.textContent)).toEqual([
      'GPT-5.6 Sol',
      'claude-opus',
      copy.notRecorded,
    ]);
    expect(rows[0]).toHaveTextContent('71%');
    const unrecorded = rows[2];
    expect(unrecorded).toHaveAttribute('data-unrecorded');
    expect(unrecorded).toHaveTextContent('7,438');
    expect(unrecorded).not.toHaveTextContent('%');
    expect(unrecorded.querySelector('.br-usage-model-bar')).toBeNull();
    expect(
      within(unrecorded).getByRole('button', { name: `About ${copy.notRecorded}` })
    ).toHaveAccessibleDescription(copy.notRecordedHelp);
  });

  it('says so in one line when no model was used in the range', async () => {
    const user = userEvent.setup();
    mocks.getUsageReport.mockResolvedValue({ data: { rows: [] } });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent(copy.none));
    await user.click(screen.getByRole('tab', { name: 'Models' }));
    expect(await screen.findByText(copy.modelsEmpty)).toBeInTheDocument();
  });

  it('on a browser surface asks for no report, hides Models and shows the longest streak', () => {
    mocks.isBrowserSurface.mockReturnValue(true);
    render(<HomeUsageCard window={windowOf()} />);

    expect(mocks.getUsageReport).not.toHaveBeenCalled();
    expect(screen.queryByRole('tab', { name: 'Models' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'About Models' })).toBeNull();
    expect(figure('Longest streak')).toHaveTextContent('5days');
  });

  it('falls back the same way when the report is refused', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    mocks.getUsageReport.mockRejectedValue(new Error('403'));
    render(<HomeUsageCard window={windowOf()} />);

    await waitFor(() => expect(screen.queryByRole('tab', { name: 'Models' })).toBeNull());
    expect(figure('Longest streak')).toHaveTextContent('5days');
  });
});

describe('HomeUsageCard cost', () => {
  const priced = (cost: number | null, hasUnpriced = false): UsageReportRow => ({
    ...report('gpt-5.6-sol', 900),
    cost,
    hasUnpriced,
  });

  it("puts the range's cost in the streak's tile once the report is read; the footnote keeps the streak", async () => {
    mocks.getUsageReport.mockResolvedValue({ data: { rows: [priced(12.5), priced(0.5)] } });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(screen.getByTestId('home-usage-cost')).toBeInTheDocument());
    expect(figure('Cost')).toHaveTextContent('$13.00');
    expect(() => figure('Streak')).toThrow();
    expect(screen.getByTestId('home-usage-streak')).toHaveTextContent('3 day streak');
  });

  it('calls a cost with unpriced usage in it a lower bound', async () => {
    mocks.getUsageReport.mockResolvedValue({
      data: { rows: [priced(2), priced(null, true)] },
    });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Cost')).toHaveTextContent('≥ $2.00'));
    expect(screen.getByRole('button', { name: 'About Cost' })).toHaveAccessibleDescription(
      /at least this much: some usage has no price/
    );
  });

  it('keeps the streak when nothing in the range has a price, or costs are hidden', async () => {
    mocks.getUsageReport.mockResolvedValue({ data: { rows: [priced(null, true)] } });
    const { unmount } = render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.6 Sol'));
    expect(figure('Streak')).toHaveTextContent('3days');
    unmount();

    localStorage.setItem('show_pricing', 'false');
    mocks.getUsageReport.mockResolvedValue({ data: { rows: [priced(5)] } });
    render(<HomeUsageCard window={windowOf()} />);
    await waitFor(() => expect(figure('Favorite model')).toHaveTextContent('GPT-5.6 Sol'));
    expect(figure('Streak')).toHaveTextContent('3days');
    expect(screen.getByTestId('home-usage-card').textContent).not.toMatch(/\$/);
  });

  it('opens the full report for the same range', async () => {
    const user = userEvent.setup();
    render(<HomeUsageCard window={windowOf()} />);
    await user.click(screen.getByRole('button', { name: 'Open the usage and cost report' }));
    const dialog = screen.getByTestId('cost-report-dialog');
    expect(dialog).toHaveAttribute('data-period', 'custom');
    expect(dialog).toHaveAttribute('data-from', '2025-10-10');
    expect(dialog).toHaveAttribute('data-to', '2026-10-09');
  });

  it('names the link without a price while costs are hidden', () => {
    localStorage.setItem('show_pricing', 'false');
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.getByRole('button', { name: 'Open the usage report' })).toHaveTextContent(
      'Usage report'
    );
  });

  it('offers no report where the report cannot be read', () => {
    mocks.isBrowserSurface.mockReturnValue(true);
    render(<HomeUsageCard window={windowOf()} />);
    expect(screen.queryByTestId('home-usage-report')).toBeNull();
  });
});

describe('HomeUsageCardLoading', () => {
  it('is the same card, disabled, with skeletons and a named status but no words', () => {
    const { container } = render(<HomeUsageCardLoading />);
    // The same ground as the loaded card, so the range track does not change colour on arrival.
    expect(screen.getByTestId('home-usage-card')).toHaveClass('br-usage-card', 'br-fill-surface');
    const status = screen.getByRole('status', { name: copy.loading });
    expect(status).toHaveTextContent('');
    expect(screen.getAllByTestId('home-usage-tile-skeleton')).toHaveLength(6);
    for (const tab of screen.getAllByRole('tab')) expect(tab).toBeDisabled();
    for (const radio of screen.getAllByRole('radio')) expect(radio).toBeDisabled();
    // One column per week the real heatmap will fill (53 or 54), seven cells each.
    expect(container.querySelectorAll('[data-testid="heatmap-loading-cell"]').length).toBe(
      7 * expectedHeatmapWeeks(371)
    );
  });
});
