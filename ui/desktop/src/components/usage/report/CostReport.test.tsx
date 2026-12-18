import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { getUsageReport, type UsageReportRow } from '../../../api';
import { CostReport } from './CostReport';
import { costReportCopy as copy } from './copy';

vi.mock('../../../api', () => ({ getUsageReport: vi.fn() }));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));
const surface = vi.hoisted(() => ({ browser: false }));
vi.mock('../../../utils/surface', () => ({ isBrowserSurface: () => surface.browser }));
const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock('../../../toasts', () => ({ toastSuccess: toasts.success, toastError: toasts.error }));

function row(extra: Partial<UsageReportRow> = {}): UsageReportRow {
  return {
    date: null,
    modelId: null,
    provider: null,
    inputTokens: 0,
    outputTokens: 0,
    totalTokens: 0,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    turns: 0,
    cost: 0,
    hasUnpriced: false,
    costExcludesCache: false,
    decisionRequests: 0,
    decisions: null,
    ...extra,
  };
}

/** One month of usage, the same records grouped four ways, as the daemon groups them. */
const GROUPS: Record<string, UsageReportRow[]> = {
  day: [
    row({ date: '2026-12-02', totalTokens: 1_000, turns: 2, cost: 2 }),
    row({ date: '2026-12-09', totalTokens: 3_000, turns: 3, cost: null, hasUnpriced: true }),
    row({ date: '2026-12-10', totalTokens: 500, turns: 1, cost: 0.5 }),
  ],
  model: [
    row({
      modelId: 'gpt-5.5-2026-04-24',
      provider: 'openai',
      totalTokens: 1_500,
      turns: 3,
      cost: 2.5,
    }),
    row({
      modelId: 'mystery-model',
      provider: 'nobody',
      totalTokens: 3_000,
      turns: 3,
      cost: null,
      hasUnpriced: true,
    }),
  ],
  provider: [
    row({ provider: 'openai', totalTokens: 1_500, turns: 3, cost: 2.5 }),
    row({ provider: 'nobody', totalTokens: 3_000, turns: 3, cost: null, hasUnpriced: true }),
  ],
  chat: [
    row({
      totalTokens: 1_000,
      turns: 2,
      cost: 2,
      chat: {
        kind: 'chat',
        sessionId: 'plan-1',
        name: 'Plan the trial',
        subagents: 1,
        subagentTotalTokens: 300,
        subagentCost: 0.4,
      },
    }),
    row({
      totalTokens: 3_000,
      turns: 3,
      cost: null,
      hasUnpriced: true,
      chat: { kind: 'deleted', subagents: 0 },
    }),
    row({ totalTokens: 500, turns: 1, cost: 0.5, chat: { kind: 'withheld', subagents: 0 } }),
  ],
};

const NOW = new Date(2026, 11, 14, 15, 30);

beforeEach(() => {
  surface.browser = false;
  vi.mocked(getUsageReport).mockReset();
  vi.mocked(getUsageReport).mockImplementation((async (options: { query: { group: string } }) => ({
    data: { rows: GROUPS[options.query.group] ?? [] },
  })) as never);
  toasts.success.mockReset();
  toasts.error.mockReset();
});

afterEach(() => {
  vi.restoreAllMocks();
  // @ts-expect-error test cleanup of the preload bridge
  delete window.electron;
});

async function renderReport(props: Partial<React.ComponentProps<typeof CostReport>> = {}) {
  const view = render(<CostReport showCosts now={NOW} {...props} />);
  await screen.findByTestId('cost-report-table');
  return view;
}

describe('CostReport', () => {
  it('asks the daemon with the proof, for this month, by day, model and the table grouping', async () => {
    await renderReport();
    const calls = vi.mocked(getUsageReport).mock.calls.map(([options]) => options);
    expect(calls.every((call) => call?.headers?.['X-User-Action' as never] === 'proof')).toBe(true);
    expect(new Set(calls.map((call) => call?.query?.group))).toEqual(new Set(['day', 'model']));
    expect(calls[0]?.query?.from).toBe(Math.floor(new Date(2026, 11, 1).getTime() / 1000));
  });

  it('heads the report with the sum of the table, and calls unpriced dollars a lower bound', async () => {
    await renderReport();
    const headline = screen.getByTestId('cost-report-headline');
    expect(screen.getByTestId('cost-report-total')).toHaveTextContent('at least $2.50');
    expect(headline).toHaveTextContent('4,500 tokens');
    expect(headline).toHaveTextContent('6 turns');
    expect(headline).toHaveTextContent('Dec 1 to Dec 14, 2026');
    // The model with no price is named in one line, never dropped.
    expect(screen.getByTestId('cost-report-unpriced')).toHaveTextContent(
      'No price for mystery-model.'
    );
  });

  it('lists models costliest first, the unpriced one last with no price', async () => {
    await renderReport();
    const rows = within(screen.getByTestId('cost-report-table')).getAllByTestId('cost-report-row');
    expect(rows.map((r) => r.querySelector('th')?.firstChild?.textContent)).toEqual([
      'GPT-5.5',
      'mystery-model',
    ]);
    expect(rows[0]).toHaveTextContent('$2.50');
    expect(rows[1]).toHaveTextContent(copy.unpricedCell);
  });

  it('groups by chat: a live chat opens, deleted and withheld chats say what they are', async () => {
    const user = userEvent.setup();
    const onOpenChat = vi.fn();
    await renderReport({ onOpenChat });
    await user.click(screen.getByRole('radio', { name: 'Chat' }));
    await waitFor(() =>
      expect(screen.getByTestId('cost-report-table')).toHaveAttribute('data-grouping', 'chat')
    );
    const table = screen.getByTestId('cost-report-table');
    expect(within(table).getByText('Includes 1 subagent, $0.40')).toBeInTheDocument();
    expect(within(table).getByText(copy.deletedChats)).toBeInTheDocument();
    expect(within(table).getByText(copy.withheldChats)).toBeInTheDocument();
    // Only the live chat is a button.
    expect(within(table).getAllByRole('button')).toHaveLength(1);
    await user.click(within(table).getByRole('button', { name: 'Open Plan the trial' }));
    expect(onOpenChat).toHaveBeenCalledWith('plan-1');
    // The headline did not move: every grouping adds up to the same total.
    expect(screen.getByTestId('cost-report-total')).toHaveTextContent('at least $2.50');
  });

  it('draws no dollar anywhere while costs are hidden', async () => {
    await renderReport({ showCosts: false });
    const report = screen.getByTestId('cost-report');
    expect(report.textContent).not.toMatch(/\$/);
    expect(screen.queryByTestId('cost-report-unpriced')).toBeNull();
    expect(
      within(screen.getByTestId('cost-report-table')).queryByRole('columnheader', { name: 'Cost' })
    ).toBeNull();
  });

  it('exports the table through the save dialog, as CSV', async () => {
    const user = userEvent.setup();
    const showSaveDialog = vi.fn(async () => ({ canceled: false, filePath: '/Users/a/usage.csv' }));
    const writeFile = vi.fn(async () => true);
    Object.assign(window, { electron: { showSaveDialog, writeFile } });
    await renderReport();
    await user.click(screen.getByRole('button', { name: copy.exportName }));
    await waitFor(() => expect(writeFile).toHaveBeenCalled());
    expect(showSaveDialog).toHaveBeenCalledWith(
      expect.objectContaining({
        defaultPath: 'biorouter-usage-2026-12-01-to-2026-12-14-by-model.csv',
      })
    );
    const [path, csv] = writeFile.mock.calls[0] as unknown as [string, string];
    expect(path).toBe('/Users/a/usage.csv');
    expect(csv.split('\n')[1]).toMatch(/^model,gpt-5\.5-2026-04-24,/);
    expect(toasts.success).toHaveBeenCalled();
  });

  it('says when the daemon cannot answer, and reads again on Retry', async () => {
    const user = userEvent.setup();
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    vi.mocked(getUsageReport).mockRejectedValue(new Error('down'));
    render(<CostReport showCosts now={NOW} />);
    expect(await screen.findByTestId('cost-report-error')).toHaveTextContent(copy.loadError);
    vi.mocked(getUsageReport).mockImplementation((async (options: {
      query: { group: string };
    }) => ({ data: { rows: GROUPS[options.query.group] ?? [] } })) as never);
    await user.click(screen.getByRole('button', { name: copy.retry }));
    expect(await screen.findByTestId('cost-report-table')).toBeInTheDocument();
  });

  it('says so when nothing was used in the period', async () => {
    vi.mocked(getUsageReport).mockResolvedValue({ data: { rows: [] } } as never);
    render(<CostReport showCosts now={NOW} />);
    expect(await screen.findByTestId('cost-report-empty')).toHaveTextContent(copy.empty);
    expect(screen.getByRole('button', { name: copy.exportName })).toBeDisabled();
  });
});
