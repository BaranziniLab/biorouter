import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import {
  UsagePanel,
  formatBilledTokens,
  formatCompactTokens,
  formatCost,
  formatCostEstimate,
  formatTokens,
} from './UsagePanel';
import { settingsUsageCopy as copy } from '../../usage/copy';
import { getUsageReport, type UsageSummaryResponse } from '../../../api';

vi.mock('../../../api', () => ({ getUsageReport: vi.fn() }));
vi.mock('../../../utils/userAction', () => ({
  userActionHeaders: async () => ({ 'X-User-Action': 'proof' }),
}));

beforeEach(() => {
  vi.mocked(getUsageReport).mockReset();
  vi.mocked(getUsageReport).mockResolvedValue({ data: { rows: [] } } as never);
});

function summary(overrides: Partial<UsageSummaryResponse> = {}): UsageSummaryResponse {
  return {
    month: '2026-07',
    monthToDate: {
      inputTokens: 33_000_000,
      outputTokens: 0,
      totalTokens: 33_000_000,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
      turns: 42,
      cost: 125,
      hasUnpriced: false,
      costExcludesCache: false,
    },
    allTime: {
      inputTokens: 66_000_000,
      outputTokens: 0,
      totalTokens: 66_000_000,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
      turns: 84,
      cost: 250,
      hasUnpriced: false,
      costExcludesCache: false,
    },
    monthlyTokenLimit: null,
    monthlyDollarLimit: null,
    tokenPercent: null,
    dollarPercent: null,
    monthlyReached: false,
    monthlyNear: false,
    ...overrides,
  };
}

describe('formatters', () => {
  it('formats tokens with thousands separators', () => {
    expect(formatTokens(13_300_000)).toBe('13,300,000');
    expect(formatTokens(0)).toBe('0');
    expect(formatTokens(null)).toBe('Not recorded');
    expect(formatCompactTokens(9_999)).toBe('9,999');
    // One compact format app-wide (usageStats.formatTokensCompact): one fraction digit.
    expect(formatCompactTokens(12_345)).toBe('12.3K');
    expect(formatCompactTokens(3_000_000)).toBe('3M');
  });

  it('distinguishes exact totals, known subtotals, and wholly unknown totals', () => {
    expect(formatBilledTokens(summary().monthToDate)).toBe('33,000,000');
    expect(
      formatBilledTokens({
        ...summary().monthToDate,
        inputTokens: 100,
        outputTokens: 20,
        cacheReadTokens: null,
        cacheCreationTokens: 5,
        totalTokens: null,
      })
    ).toBe('125');
    expect(
      formatBilledTokens({
        ...summary().monthToDate,
        inputTokens: 0,
        outputTokens: 0,
        cacheReadTokens: null,
        cacheCreationTokens: null,
        totalTokens: null,
      })
    ).toBe('Unavailable');
  });

  it('formats cost in the shared dollar format, and null as unavailable', () => {
    expect(formatCost(5)).toBe('$5.00');
    expect(formatCost(0.004)).toBe('$0.004');
    expect(formatCost(null)).toBe('Unavailable');
    expect(formatCost(undefined)).toBe('Unavailable');
    expect(formatCostEstimate(5)).toBe('$5.00');
    expect(formatCostEstimate(null)).toBe('Unavailable');
  });
});

describe('UsagePanel', () => {
  it('says this month in one row, cost first, and opens the full report', async () => {
    const user = userEvent.setup();
    render(<UsagePanel summary={summary()} />);

    const panel = screen.getByTestId('usage-panel');
    expect(within(panel).getByText(copy.rowLabel)).toBeTruthy();
    expect(
      within(panel).getByRole('button', { name: 'About This month' })
    ).toHaveAccessibleDescription(copy.rowHelp('2026-07'));
    expect(within(panel).getByText('33M')).toHaveAttribute('title', '33,000,000');
    expect(panel).toHaveTextContent('$125.00 · 33M tokens · 42 turns');
    // The report is not on the page until it is asked for.
    expect(screen.queryByTestId('cost-report-dialog')).toBeNull();
    expect(getUsageReport).not.toHaveBeenCalled();

    const open = screen.getByRole('button', { name: copy.detailsName });
    expect(open).toHaveTextContent(copy.details);
    await user.click(open);

    const dialog = await screen.findByTestId('cost-report-dialog');
    expect(within(dialog).getByRole('heading', { name: 'Usage and cost' })).toBeTruthy();
    // ModalShell's XL size: a table and a chart need the room.
    expect(screen.getByRole('dialog')).toHaveClass('sm:max-w-[800px]');
    expect(await screen.findByTestId('cost-report-empty')).toBeTruthy();
  });

  it('says the cost is a lower bound when part of the month has no price, as the report does', () => {
    render(
      <UsagePanel
        summary={summary({ monthToDate: { ...summary().monthToDate, hasUnpriced: true } })}
      />
    );
    expect(screen.getByTestId('usage-panel')).toHaveTextContent('≥ $125.00 · 33M tokens');
    expect(screen.getByText('≥ $125.00')).toHaveAttribute(
      'title',
      'At least $125.00. Some of this usage has no price.'
    );
  });

  it('names its registry entry, so search and the settings tools can point at it', () => {
    render(<UsagePanel summary={summary()} />);
    expect(
      screen.getByTestId('usage-panel').querySelector('[data-setting-id="elsewhere.usage_report"]')
    ).not.toBeNull();
  });
});

describe('UsagePanel with costs hidden (Settings > Chats > Show costs off, V4-02)', () => {
  it('keeps the row and says tokens and turns, with no dollar figure', () => {
    render(<UsagePanel summary={summary()} showCosts={false} />);
    const panel = screen.getByTestId('usage-panel');
    expect(panel).toHaveTextContent('33M tokens · 42 turns');
    expect(panel.textContent).not.toContain('$');
    expect(screen.getByRole('button', { name: copy.detailsName })).toBeTruthy();
    const help = within(panel).getByRole('button', { name: 'About This month' });
    expect(help).toHaveAccessibleDescription(copy.rowHelpNoCost('2026-07'));
    expect(copy.rowHelpNoCost('2026-07')).not.toMatch(/cost|price|\$/i);
  });

  it('draws every cost when the prop is left out, as before', () => {
    render(<UsagePanel summary={summary()} />);
    expect(screen.getByTestId('usage-panel')).toHaveTextContent('$125.00 · 33M tokens · 42 turns');
  });
});
