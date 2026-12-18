import type { UsageReportChat, UsageReportRow } from '../../../api';
import { billedTokens, knownBilledTokens } from '../../../utils/usageAccounting';
import { decisionModelName, isDecisionUsageRow } from '../../../utils/usageStats';
import { modelDisplayName, providerDisplayName } from '../../bottom_menu/modelLabel';
import { MODEL_NOT_RECORDED } from '../copy';
import { costReportCopy as copy } from './copy';

/**
 * The cost report's arithmetic, kept apart from React so every rule is tested
 * without a renderer: which window a period covers, how the chart's buckets
 * are filled, how a table is ordered, what the headline sums to, and the CSV.
 *
 * The one promise the report makes is that **its total is the sum of its
 * rows**: the headline is summed here from the very rows the table draws, and
 * the daemon prices every grouping from one grain (`usage_by_chat.rs`), so
 * "By chat" and "By model" add up to the same figure.
 */

export type ReportPeriod =
  | 'this_month'
  | 'last_month'
  | 'last_30_days'
  | 'last_year'
  | 'all_time'
  | 'custom';

export type ReportGrouping = 'model' | 'provider' | 'chat' | 'day';

export const REPORT_PERIODS: readonly ReportPeriod[] = [
  'this_month',
  'last_month',
  'last_30_days',
  'last_year',
  'all_time',
  'custom',
];

export const REPORT_GROUPINGS: readonly ReportGrouping[] = ['model', 'provider', 'chat', 'day'];

/** A chosen range, as two local `YYYY-MM-DD` days, both inclusive. */
export interface CustomRange {
  from: string;
  to: string;
}

export interface PeriodWindow {
  /** Inclusive bounds, unix seconds, as `GET /usage/report` takes them. */
  from: number;
  to: number;
  /** First and last local day the window covers. */
  firstDay: string;
  lastDay: string;
  /** What one chart bar stands for. */
  bucket: 'day' | 'month';
}

/** Ranges longer than this are charted by month. */
const MAX_DAY_BARS = 62;

export function isoDay(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

export function parseDay(day: string): Date | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!match) return null;
  const date = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
  return isoDay(date) === day ? date : null;
}

function seconds(date: Date): number {
  return Math.floor(date.getTime() / 1000);
}

/** Local midnight `days` days before `date`'s own day. */
function midnightDaysBefore(date: Date, days: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() - days);
}

function daysBetween(first: Date, last: Date): number {
  // Rounded: a daylight-saving day is 23 or 25 hours long.
  return Math.round((last.getTime() - first.getTime()) / 86_400_000) + 1;
}

/**
 * The window a period covers. Every window starts at a LOCAL midnight, because
 * a deleted chat's spend is dated at its day's local midnight: a window that
 * started anywhere else would drop it.
 */
export function periodWindow(
  period: ReportPeriod,
  now: Date,
  custom?: CustomRange | null
): PeriodWindow {
  const today = midnightDaysBefore(now, 0);
  const nowSeconds = seconds(now);
  switch (period) {
    case 'this_month': {
      const first = new Date(now.getFullYear(), now.getMonth(), 1);
      return {
        from: seconds(first),
        to: nowSeconds,
        firstDay: isoDay(first),
        lastDay: isoDay(today),
        bucket: 'day',
      };
    }
    case 'last_month': {
      const first = new Date(now.getFullYear(), now.getMonth() - 1, 1);
      const nextFirst = new Date(now.getFullYear(), now.getMonth(), 1);
      const last = new Date(now.getFullYear(), now.getMonth(), 0);
      return {
        from: seconds(first),
        to: seconds(nextFirst) - 1,
        firstDay: isoDay(first),
        lastDay: isoDay(last),
        bucket: 'day',
      };
    }
    case 'last_30_days': {
      const first = midnightDaysBefore(now, 29);
      return {
        from: seconds(first),
        to: nowSeconds,
        firstDay: isoDay(first),
        lastDay: isoDay(today),
        bucket: 'day',
      };
    }
    case 'last_year': {
      const first = new Date(now.getFullYear(), now.getMonth() - 11, 1);
      return {
        from: seconds(first),
        to: nowSeconds,
        firstDay: isoDay(first),
        lastDay: isoDay(today),
        bucket: 'month',
      };
    }
    case 'all_time':
      return { from: 0, to: nowSeconds, firstDay: '', lastDay: isoDay(today), bucket: 'month' };
    case 'custom': {
      const range = normalizeCustomRange(custom, now);
      const first = parseDay(range.from) ?? today;
      const last = parseDay(range.to) ?? today;
      const end = new Date(last.getFullYear(), last.getMonth(), last.getDate() + 1);
      return {
        from: seconds(first),
        to: Math.min(seconds(end) - 1, Math.max(nowSeconds, seconds(first))),
        firstDay: isoDay(first),
        lastDay: isoDay(last),
        bucket: daysBetween(first, last) > MAX_DAY_BARS ? 'month' : 'day',
      };
    }
  }
}

/**
 * A chosen range a person can read back: both days valid, in order, and not
 * past today. A missing or broken day falls back to this month so far.
 */
export function normalizeCustomRange(
  range: CustomRange | null | undefined,
  now: Date
): CustomRange {
  const today = isoDay(now);
  const monthStart = isoDay(new Date(now.getFullYear(), now.getMonth(), 1));
  let from = range && parseDay(range.from) ? range.from : monthStart;
  let to = range && parseDay(range.to) ? range.to : today;
  if (to > today) to = today;
  if (from > today) from = today;
  if (from > to) [from, to] = [to, from];
  return { from, to };
}

/** The daemon grouping that answers a table. */
export function tableGroup(grouping: ReportGrouping): 'model' | 'provider' | 'chat' | 'day' {
  return grouping;
}

// ---------------------------------------------------------------------------
// Chart buckets
// ---------------------------------------------------------------------------

export interface ChartBar {
  /** `YYYY-MM-DD` or `YYYY-MM`. */
  key: string;
  /** Dollars, or tokens while costs are hidden. */
  value: number;
  /** The bar's dollars are a lower bound, or partly unpriced. */
  partial: boolean;
  tokens: number;
  cost: number | null;
}

function monthKey(date: Date): string {
  return isoDay(date).slice(0, 7);
}

/** Every bucket key from the window's first to its last, so an idle day still has its place. */
export function bucketKeys(window: PeriodWindow, rows: readonly UsageReportRow[]): string[] {
  if (window.bucket === 'day') {
    const first = parseDay(window.firstDay);
    const last = parseDay(window.lastDay);
    if (!first || !last) return [];
    const keys: string[] = [];
    for (let day = first; day <= last; day = midnightDaysBefore(day, -1)) {
      keys.push(isoDay(day));
    }
    return keys;
  }
  // All time starts at the first month that has usage.
  const dated = rows.map((row) => row.date).filter((date): date is string => !!date);
  const firstKey =
    window.firstDay !== ''
      ? window.firstDay.slice(0, 7)
      : dated.length > 0
        ? dated.reduce((a, b) => (a < b ? a : b)).slice(0, 7)
        : null;
  if (!firstKey) return [];
  const [y, m] = firstKey.split('-').map(Number);
  const last = window.lastDay.slice(0, 7);
  const keys: string[] = [];
  for (let month = new Date(y, m - 1, 1); monthKey(month) <= last; ) {
    keys.push(monthKey(month));
    month = new Date(month.getFullYear(), month.getMonth() + 1, 1);
  }
  return keys;
}

/** The chart's bars: one per bucket of the window, zero where nothing was spent. */
export function chartBars(
  window: PeriodWindow,
  rows: readonly UsageReportRow[],
  showCosts: boolean
): ChartBar[] {
  const byKey = new Map(rows.map((row) => [row.date ?? '', row]));
  return bucketKeys(window, rows).map((key) => {
    const row = byKey.get(key);
    const tokens = row ? rowTokens(row) : 0;
    const cost = row ? (row.cost ?? null) : 0;
    return {
      key,
      tokens,
      cost,
      value: showCosts ? (cost ?? 0) : tokens,
      partial: row ? costIsPartial(row) : false,
    };
  });
}

// ---------------------------------------------------------------------------
// Rows and totals
// ---------------------------------------------------------------------------

/** A row's tokens: the certified billed total, else what was measured. */
export function rowTokens(row: UsageReportRow): number {
  return billedTokens(row) ?? knownBilledTokens(row);
}

export function costIsPartial(row: Pick<UsageReportRow, 'hasUnpriced' | 'costExcludesCache'>) {
  return row.hasUnpriced || row.costExcludesCache;
}

export interface ReportTotals {
  /** Priced dollars of every row; `null` when nothing is priced. */
  cost: number | null;
  /** The dollars leave something out: an unpriced model, or a cache rate. */
  costPartial: boolean;
  tokens: number;
  /** Some tokens were measured only in part. */
  tokensPartial: boolean;
  turns: number;
  decisionRequests: number;
  rows: number;
}

/** The headline: the sum of the rows the table draws, nothing else. */
export function sumRows(rows: readonly UsageReportRow[]): ReportTotals {
  let cost = 0;
  let priced = false;
  let costPartial = false;
  let tokens = 0;
  let tokensPartial = false;
  let turns = 0;
  let decisionRequests = 0;
  for (const row of rows) {
    if (row.cost != null && Number.isFinite(row.cost)) {
      cost += row.cost;
      priced = true;
    }
    costPartial ||= costIsPartial(row) || (row.cost == null && rowTokens(row) > 0);
    tokens += rowTokens(row);
    tokensPartial ||= billedTokens(row) === null;
    turns += row.turns;
    decisionRequests += row.decisionRequests ?? 0;
  }
  return {
    cost: priced ? cost : rows.length === 0 ? 0 : null,
    costPartial,
    tokens,
    tokensPartial,
    turns,
    decisionRequests,
    rows: rows.length,
  };
}

/**
 * The table's order: costliest first (heaviest first while costs are hidden),
 * an unpriced row after every priced one. By day reads newest first, as a
 * ledger does; the chart above it is the chronological view.
 */
export function sortRows(
  rows: readonly UsageReportRow[],
  grouping: ReportGrouping,
  showCosts: boolean
): UsageReportRow[] {
  const sorted = [...rows];
  if (grouping === 'day') {
    return sorted.sort((a, b) => (b.date ?? '').localeCompare(a.date ?? ''));
  }
  return sorted.sort((a, b) => {
    if (showCosts) {
      const byCost = (b.cost ?? -1) - (a.cost ?? -1);
      if (byCost !== 0) return byCost;
    }
    return rowTokens(b) - rowTokens(a) || b.turns - a.turns;
  });
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

export interface RowName {
  /** The first line. */
  name: string;
  /** The second line, or null. */
  detail: string | null;
  /** A chat this row can open. */
  sessionId: string | null;
  /** A row that names no one thing (deleted chats, chats not shown): muted. */
  muted: boolean;
}

function chatName(chat: UsageReportChat): string {
  switch (chat.kind) {
    case 'deleted':
      return copy.deletedChats;
    case 'withheld':
      return copy.withheldChats;
    default:
      return chat.name?.trim() ? chat.name.trim() : copy.untitledChat;
  }
}

/**
 * The decision instances of three providers, by the name a person knows them by: a decision
 * provider's key is never printed (`decisions/decisionWords.ts`), and none of them is in the chat
 * provider list `providerDisplayName` reads.
 */
const DECISION_PROVIDER_NAMES: Readonly<Record<string, string>> = {
  baseten_decision: 'Baseten',
  ollama_decision: 'Ollama',
  llamacpp_decision: 'Llama Server',
};

/** A provider's display name, else its decision name, else its key. */
export function providerName(provider: string): string {
  return providerDisplayName(provider) ?? DECISION_PROVIDER_NAMES[provider] ?? provider;
}

/** How one row of a grouping is named, on one line and a quieter second. */
export function rowName(
  row: UsageReportRow,
  grouping: ReportGrouping,
  showCosts: boolean
): RowName {
  switch (grouping) {
    case 'model': {
      if (!row.modelId) {
        return { name: MODEL_NOT_RECORDED, detail: null, sessionId: null, muted: true };
      }
      if (isDecisionUsageRow(row)) {
        return {
          name: decisionModelName(row.modelId),
          detail: copy.decisionModel(row.decisionRequests ?? 0),
          sessionId: null,
          muted: false,
        };
      }
      return {
        name: modelDisplayName(row.modelId),
        detail: row.provider ? providerName(row.provider) : null,
        sessionId: null,
        muted: false,
      };
    }
    case 'provider': {
      if (!row.provider) {
        return { name: copy.unknownProvider, detail: null, sessionId: null, muted: true };
      }
      return {
        name: providerName(row.provider),
        detail: row.decisions && row.turns === 0 ? copy.decisionProvider : null,
        sessionId: null,
        muted: false,
      };
    }
    case 'chat': {
      const chat = row.chat;
      if (!chat) return { name: copy.untitledChat, detail: null, sessionId: null, muted: true };
      const muted = chat.kind === 'deleted' || chat.kind === 'withheld';
      const details: string[] = [];
      if (chat.kind === 'scheduled') details.push(copy.scheduledRun);
      if (chat.kind === 'subagent') details.push(copy.subagentAlone);
      if ((chat.subagents ?? 0) > 0) {
        details.push(
          copy.includesSubagents(
            chat.subagents ?? 0,
            showCosts && chat.subagentCost != null ? chat.subagentCost : null
          )
        );
      }
      if (chat.kind === 'deleted') details.push(copy.deletedDetail);
      return {
        name: chatName(chat),
        detail: details.length > 0 ? details.join(' · ') : null,
        sessionId: muted ? null : (chat.sessionId ?? null),
        muted,
      };
    }
    case 'day':
      return {
        name: formatDay(row.date ?? ''),
        detail: null,
        sessionId: null,
        muted: false,
      };
  }
}

/**
 * Every row's name, with two model rows that would read alike (two snapshots of one model from
 * one provider) told apart by their raw ids, so no two lines of the table look the same.
 */
export function rowNames(
  rows: readonly UsageReportRow[],
  grouping: ReportGrouping,
  showCosts: boolean
): RowName[] {
  const names = rows.map((row) => rowName(row, grouping, showCosts));
  if (grouping !== 'model') return names;
  const seen = new Map<string, number>();
  for (const name of names) {
    const key = `${name.name}\u0000${name.detail ?? ''}`;
    seen.set(key, (seen.get(key) ?? 0) + 1);
  }
  return names.map((name, index) => {
    const id = rows[index].modelId;
    const key = `${name.name}\u0000${name.detail ?? ''}`;
    if (!id || (seen.get(key) ?? 0) < 2) return name;
    return { ...name, detail: name.detail ? `${name.detail} · ${id}` : id };
  });
}

/** `Mon, Dec 14`; a month key as `December 2026`. */
export function formatDay(key: string): string {
  if (/^\d{4}-\d{2}$/.test(key)) {
    const [y, m] = key.split('-').map(Number);
    return new Date(y, m - 1, 1).toLocaleDateString('en-US', { month: 'long', year: 'numeric' });
  }
  const date = parseDay(key);
  if (!date) return key || copy.unknownDay;
  return date.toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric' });
}

/** `Dec 1 to Dec 14, 2026`, or `All time`. */
export function windowLabel(
  window: PeriodWindow,
  period: ReportPeriod,
  rows: readonly UsageReportRow[] = []
): string {
  if (period === 'all_time') {
    // The select already says All time; the label says where the record starts.
    const first = rows
      .map((row) => row.date ?? '')
      .filter((key) => /^\d{4}-\d{2}/.test(key))
      .sort()[0];
    if (!first) return copy.periods.all_time;
    const [y, m] = first.split('-').map(Number);
    return copy.since(
      new Date(y, m - 1, 1).toLocaleDateString('en-US', { month: 'long', year: 'numeric' })
    );
  }
  const first = parseDay(window.firstDay);
  const last = parseDay(window.lastDay);
  if (!first || !last) return '';
  const sameYear = first.getFullYear() === last.getFullYear();
  const short: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' };
  const long: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric', year: 'numeric' };
  const a = first.toLocaleDateString('en-US', sameYear ? short : long);
  const b = last.toLocaleDateString('en-US', long);
  return isoDay(first) === isoDay(last) ? b : copy.between(a, b);
}

/**
 * The models in the period with usage Biorouter has no price for, named, so
 * an unpriced spend is never dropped silently. Decision models with no meter
 * (a local model) cost nothing and are not listed.
 */
export function unpricedModels(modelRows: readonly UsageReportRow[]): string[] {
  const names = modelRows
    .filter((row) => {
      if (rowTokens(row) <= 0 && row.turns <= 0) return false;
      if (row.cost == null)
        return !(row.decisions && !row.decisions.hasUnpriced && row.turns === 0);
      return row.hasUnpriced;
    })
    .map((row) => {
      if (!row.modelId) return MODEL_NOT_RECORDED;
      return isDecisionUsageRow(row)
        ? decisionModelName(row.modelId)
        : modelDisplayName(row.modelId);
    });
  return Array.from(new Set(names));
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

function csvField(value: string): string {
  return /[",\r\n]/.test(value) ? `"${value.replace(/"/g, '""')}"` : value;
}

/**
 * The rows as CSV, in the same columns as `biorouter usage --csv`. With costs
 * hidden the two cost columns are left out. An unpriced row's cost is empty
 * and says `unpriced`; a lower bound says so.
 */
export function reportCsv(
  rows: readonly UsageReportRow[],
  grouping: ReportGrouping,
  showCosts: boolean
): string {
  const header = [
    'group',
    'name',
    'date',
    'model',
    'provider',
    'chat_id',
    'input_tokens',
    'output_tokens',
    'cache_read_tokens',
    'cache_write_tokens',
    'total_tokens',
    'turns',
    'decision_requests',
    ...(showCosts ? ['cost_usd', 'cost_note'] : []),
  ];
  const optional = (value: number | null | undefined) => (value == null ? '' : String(value));
  const lines = rows.map((row) => {
    const name = rowName(row, grouping, false);
    const label =
      grouping === 'chat' && (row.chat?.subagents ?? 0) > 0
        ? `${name.name} (+${row.chat?.subagents} subagent${row.chat?.subagents === 1 ? '' : 's'})`
        : grouping === 'model' && row.modelId
          ? row.modelId
          : grouping === 'provider' && row.provider
            ? row.provider
            : grouping === 'day'
              ? (row.date ?? '')
              : name.name;
    const note = row.cost == null ? 'unpriced' : costIsPartial(row) ? 'lower bound' : '';
    const fields = [
      grouping,
      label,
      row.date ?? '',
      row.modelId ?? '',
      row.provider ?? '',
      row.chat?.sessionId ?? '',
      String(row.inputTokens),
      String(row.outputTokens),
      optional(row.cacheReadTokens),
      optional(row.cacheCreationTokens),
      optional(row.totalTokens),
      String(row.turns),
      String(row.decisionRequests ?? 0),
      ...(showCosts ? [row.cost == null ? '' : row.cost.toFixed(6), note] : []),
    ];
    return fields.map(csvField).join(',');
  });
  return [header.join(','), ...lines].join('\n') + '\n';
}

/** `biorouter-usage-2026-12-01-to-2026-12-14-by-model.csv`. */
export function exportFileName(window: PeriodWindow, grouping: ReportGrouping): string {
  const first = window.firstDay || 'start';
  return `biorouter-usage-${first}-to-${window.lastDay}-by-${grouping}.csv`;
}
