import { describe, expect, it } from 'vitest';
import type { UsageReportRow } from '../../../api';
import {
  bucketKeys,
  chartBars,
  exportFileName,
  normalizeCustomRange,
  periodWindow,
  reportCsv,
  rowName,
  rowNames,
  sortRows,
  sumRows,
  unpricedModels,
  windowLabel,
} from './costReportData';
import { costReportCopy as copy } from './copy';

function row(extra: Partial<UsageReportRow> = {}): UsageReportRow {
  return {
    date: null,
    modelId: null,
    provider: null,
    inputTokens: 600,
    outputTokens: 400,
    totalTokens: 1_000,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    turns: 2,
    cost: 1,
    hasUnpriced: false,
    costExcludesCache: false,
    decisionRequests: 0,
    decisions: null,
    ...extra,
  };
}

const seconds = (date: Date) => Math.floor(date.getTime() / 1000);

describe('periodWindow', () => {
  const now = new Date(2026, 11, 14, 15, 30);

  it('starts this month at local midnight on the 1st and ends now, by day', () => {
    const window = periodWindow('this_month', now);
    expect(window.from).toBe(seconds(new Date(2026, 11, 1)));
    expect(window.to).toBe(seconds(now));
    expect([window.firstDay, window.lastDay, window.bucket]).toEqual([
      '2026-12-01',
      '2026-12-14',
      'day',
    ]);
  });

  it('covers the whole of last month, across a year end, and stops before this one', () => {
    const window = periodWindow('last_month', new Date(2026, 0, 10, 9));
    expect(window.from).toBe(seconds(new Date(2025, 11, 1)));
    expect(window.to).toBe(seconds(new Date(2026, 0, 1)) - 1);
    expect([window.firstDay, window.lastDay]).toEqual(['2025-12-01', '2025-12-31']);
  });

  it('counts the last 30 days with today, from a local midnight', () => {
    const window = periodWindow('last_30_days', now);
    expect(window.firstDay).toBe('2026-11-15');
    expect(window.from).toBe(seconds(new Date(2026, 10, 15)));
  });

  it('charts twelve months, and all time, by month', () => {
    const year = periodWindow('last_year', now);
    expect(year.firstDay).toBe('2026-01-01');
    expect(year.bucket).toBe('month');
    const all = periodWindow('all_time', now);
    expect(all.from).toBe(0);
    expect(all.bucket).toBe('month');
  });

  it('charts a chosen range by day up to two months, by month past that', () => {
    const short = periodWindow('custom', now, { from: '2026-12-01', to: '2026-12-07' });
    expect(short.bucket).toBe('day');
    expect(short.to).toBe(seconds(new Date(2026, 11, 8)) - 1);
    const long = periodWindow('custom', now, { from: '2026-01-01', to: '2026-12-14' });
    expect(long.bucket).toBe('month');
    // A range that ends today ends now, not at midnight tonight.
    expect(long.to).toBe(seconds(now));
  });
});

describe('normalizeCustomRange', () => {
  const now = new Date(2026, 11, 14, 12);

  it('puts the days in order and never past today', () => {
    expect(normalizeCustomRange({ from: '2026-12-10', to: '2026-12-02' }, now)).toEqual({
      from: '2026-12-02',
      to: '2026-12-10',
    });
    expect(normalizeCustomRange({ from: '2026-12-01', to: '2027-01-01' }, now)).toEqual({
      from: '2026-12-01',
      to: '2026-12-14',
    });
  });

  it('falls back to this month for a day that cannot be read', () => {
    expect(normalizeCustomRange({ from: 'not a day', to: '2026-02-30' }, now)).toEqual({
      from: '2026-12-01',
      to: '2026-12-14',
    });
    expect(normalizeCustomRange(null, now)).toEqual({ from: '2026-12-01', to: '2026-12-14' });
  });
});

describe('chartBars', () => {
  it('gives every day of the window a bar, zero where nothing was used', () => {
    const window = periodWindow('custom', new Date(2026, 11, 14), {
      from: '2026-12-01',
      to: '2026-12-05',
    });
    const bars = chartBars(window, [row({ date: '2026-12-03', cost: 2.5 })], true);
    expect(bars.map((bar) => [bar.key, bar.value])).toEqual([
      ['2026-12-01', 0],
      ['2026-12-02', 0],
      ['2026-12-03', 2.5],
      ['2026-12-04', 0],
      ['2026-12-05', 0],
    ]);
  });

  it('draws tokens while costs are hidden, and marks a bar whose cost is a lower bound', () => {
    const window = periodWindow('this_month', new Date(2026, 11, 2, 9));
    const bars = chartBars(
      window,
      [row({ date: '2026-12-02', cost: 1, hasUnpriced: true, totalTokens: 5_000 })],
      false
    );
    expect(bars[1]).toMatchObject({ key: '2026-12-02', value: 5_000, partial: true });
  });

  it('starts all time at the first month with usage', () => {
    const window = periodWindow('all_time', new Date(2026, 2, 3));
    expect(bucketKeys(window, [row({ date: '2025-11' }), row({ date: '2026-01' })])).toEqual([
      '2025-11',
      '2025-12',
      '2026-01',
      '2026-02',
      '2026-03',
    ]);
  });
});

describe('sumRows', () => {
  it('is exactly the sum of the rows it is given', () => {
    const totals = sumRows([
      row({ cost: 1.25, totalTokens: 1_000, turns: 2 }),
      row({ cost: 0.5, totalTokens: 500, turns: 1, decisionRequests: 3 }),
    ]);
    expect(totals).toMatchObject({
      cost: 1.75,
      tokens: 1_500,
      turns: 3,
      decisionRequests: 3,
      costPartial: false,
    });
  });

  it('keeps unpriced tokens in the total and calls the dollars a lower bound', () => {
    const totals = sumRows([row({ cost: 2 }), row({ cost: null, hasUnpriced: true })]);
    expect(totals.cost).toBe(2);
    expect(totals.tokens).toBe(2_000);
    expect(totals.costPartial).toBe(true);
  });

  it('says nothing is priced rather than $0 when no row has a price', () => {
    expect(sumRows([row({ cost: null, hasUnpriced: true })]).cost).toBeNull();
    expect(sumRows([]).cost).toBe(0);
  });
});

describe('sortRows', () => {
  it('orders by cost, an unpriced row last, and by day newest first', () => {
    const rows = [
      row({ modelId: 'a', cost: 1 }),
      row({ modelId: 'b', cost: null, hasUnpriced: true, totalTokens: 9_000 }),
      row({ modelId: 'c', cost: 5 }),
    ];
    expect(sortRows(rows, 'model', true).map((r) => r.modelId)).toEqual(['c', 'a', 'b']);
    // With costs hidden, the heaviest first.
    expect(sortRows(rows, 'model', false).map((r) => r.modelId)).toEqual(['b', 'a', 'c']);
    const days = [row({ date: '2026-12-01' }), row({ date: '2026-12-09' })];
    expect(sortRows(days, 'day', true).map((r) => r.date)).toEqual(['2026-12-09', '2026-12-01']);
  });
});

describe('rowName', () => {
  it('opens a live chat and names its subagents with their cost', () => {
    const name = rowName(
      row({
        chat: {
          kind: 'chat',
          sessionId: 's1',
          name: 'Plan the trial',
          subagents: 2,
          subagentCost: 0.4,
        },
      }),
      'chat',
      true
    );
    expect(name).toEqual({
      name: 'Plan the trial',
      detail: 'Includes 2 subagents, $0.40',
      sessionId: 's1',
      muted: false,
    });
    // With costs hidden the subagents' dollars go too.
    expect(
      rowName(
        row({ chat: { kind: 'chat', sessionId: 's1', subagents: 1, subagentCost: 0.4 } }),
        'chat',
        false
      ).detail
    ).toBe('Includes 1 subagent');
  });

  it('names deleted and withheld chats, which open nothing', () => {
    const deleted = rowName(row({ chat: { kind: 'deleted', subagents: 0 } }), 'chat', true);
    expect(deleted).toMatchObject({ name: copy.deletedChats, sessionId: null, muted: true });
    const withheld = rowName(row({ chat: { kind: 'withheld', subagents: 0 } }), 'chat', true);
    expect(withheld).toMatchObject({ name: copy.withheldChats, sessionId: null, muted: true });
  });

  it('names a decision model by its own name and says it counts requests', () => {
    const name = rowName(
      row({
        modelId: 'decision-models/baseten-joey-2b-latest',
        provider: 'baseten_decision',
        turns: 0,
        decisionRequests: 12,
        decisions: {
          inputTokens: 10,
          outputTokens: 2,
          totalTokens: 12,
          cost: 0.01,
          hasUnpriced: false,
          hasUnmetered: false,
        },
      }),
      'model',
      true
    );
    expect(name.name).toBe('joey-1');
    expect(name.detail).toBe('Decision model, 12 requests');
  });
});

describe('provider names', () => {
  it('names a decision provider as a person knows it, never by its key', () => {
    const name = rowName(
      row({
        provider: 'baseten_decision',
        turns: 0,
        decisionRequests: 3,
        decisions: {
          inputTokens: 1,
          outputTokens: 1,
          totalTokens: 2,
          cost: 0.01,
          hasUnpriced: false,
          hasUnmetered: false,
        },
      }),
      'provider',
      true
    );
    expect(name).toMatchObject({ name: 'Baseten', detail: 'Decision models' });
    expect(rowName(row({ provider: 'llamacpp_decision' }), 'provider', true).name).toBe(
      'Llama Server'
    );
  });
});

describe('rowNames', () => {
  it('tells two snapshots of one model from one provider apart by their ids', () => {
    const names = rowNames(
      [
        row({ modelId: 'gpt-5.5-2026-04-24', provider: 'openai' }),
        row({ modelId: 'gpt-5.5-2026-06-01', provider: 'openai' }),
        row({ modelId: 'glm-5.2', provider: 'zai' }),
      ],
      'model',
      true
    );
    expect(names[0].detail).toMatch(/gpt-5\.5-2026-04-24$/);
    expect(names[1].detail).toMatch(/gpt-5\.5-2026-06-01$/);
    expect(names[2].detail).not.toMatch(/glm-5\.2/);
  });
});

describe('unpricedModels', () => {
  it('names the models with usage and no price, never a local decision model', () => {
    const names = unpricedModels([
      row({ modelId: 'gpt-5.5-2026-04-24', cost: 3 }),
      row({ modelId: 'mystery-model', cost: null, hasUnpriced: true }),
      row({
        modelId: 'qwen3.8:27b',
        turns: 0,
        cost: null,
        decisionRequests: 4,
        decisions: {
          inputTokens: 1,
          outputTokens: 1,
          totalTokens: 2,
          cost: null,
          hasUnpriced: false,
          hasUnmetered: true,
        },
      }),
    ]);
    expect(names).toEqual(['mystery-model']);
  });
});

describe('reportCsv', () => {
  it('writes one line per row, the same columns as the CLI, quoting what needs it', () => {
    const csv = reportCsv(
      [
        row({ chat: { kind: 'chat', sessionId: 's1', name: 'Budget, "draft"', subagents: 1 } }),
        row({ chat: { kind: 'deleted', subagents: 0 }, cost: null, hasUnpriced: true }),
      ],
      'chat',
      true
    );
    const lines = csv.trimEnd().split('\n');
    expect(lines[0]).toBe(
      'group,name,date,model,provider,chat_id,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,total_tokens,turns,decision_requests,cost_usd,cost_note'
    );
    expect(lines[1]).toBe(
      'chat,"Budget, ""draft"" (+1 subagent)",,,,s1,600,400,0,0,1000,2,0,1.000000,'
    );
    expect(lines[2]).toBe('chat,Deleted chats,,,,,600,400,0,0,1000,2,0,,unpriced');
  });

  it('leaves the cost columns out while costs are hidden', () => {
    const csv = reportCsv([row({ modelId: 'gpt-5.5' })], 'model', false);
    expect(csv.split('\n')[0]).not.toMatch(/cost/);
    expect(csv).not.toMatch(/1\.000000/);
  });

  it('names the file by its days and grouping', () => {
    const window = periodWindow('this_month', new Date(2026, 11, 14, 9));
    expect(exportFileName(window, 'provider')).toBe(
      'biorouter-usage-2026-12-01-to-2026-12-14-by-provider.csv'
    );
  });
});

describe('windowLabel', () => {
  it('reads the days a period covers', () => {
    const now = new Date(2026, 11, 14, 9);
    expect(windowLabel(periodWindow('this_month', now), 'this_month')).toBe(
      'Dec 1 to Dec 14, 2026'
    );
    expect(windowLabel(periodWindow('last_year', now), 'last_year')).toBe('Jan 1 to Dec 14, 2026');
    expect(windowLabel(periodWindow('all_time', now), 'all_time')).toBe('All time');
    // Once the record is read, all time says where it starts.
    expect(
      windowLabel(periodWindow('all_time', now), 'all_time', [
        row({ date: '2026-03' }),
        row({ date: '2025-11' }),
      ])
    ).toBe('Since November 2025');
  });
});
