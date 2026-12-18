import { formatUsd } from '../../../utils/formatUsd';
import type { ReportGrouping, ReportPeriod } from './costReportData';

/**
 * Every string the cost report shows (Settings > Usage and cost > Open report, and Home's usage
 * card's way in). Tests import these rather than repeating them. Sentence case, "chat", no dashes
 * as punctuation, and an InfoTip is at most two sentences.
 */
const GROUPINGS = {
  model: 'Model',
  provider: 'Provider',
  chat: 'Chat',
  day: 'Day',
} satisfies Record<ReportGrouping, string>;

export const costReportCopy = {
  title: 'Usage and cost',
  /** The dialog's description for assistive tech. */
  description: 'What was spent, on what and when, across every chat.',
  periodLabel: 'Period',
  periods: {
    this_month: 'This month',
    last_month: 'Last month',
    last_30_days: 'Last 30 days',
    last_year: 'Last 12 months',
    all_time: 'All time',
    custom: 'Choose dates…',
  } satisfies Record<ReportPeriod, string>,
  customFrom: 'From',
  customTo: 'To',
  between: (a: string, b: string) => `${a} to ${b}`,
  /** All time's label once the first month with usage is known: `Since January 2026`. */
  since: (month: string) => `Since ${month}`,
  groupingLabel: 'Group by',
  groupings: GROUPINGS,
  /** The chart's name, for assistive tech. */
  chartLabel: (bucket: 'day' | 'month', costs: boolean) =>
    `${costs ? 'Cost' : 'Tokens'} by ${bucket}`,
  /** The bar's readout: "Dec 3: $1.24, 84,210 tokens". */
  barReadout: (label: string, value: string) => `${label}: ${value}`,
  loading: 'Loading usage…',
  loadError: 'Usage could not be loaded.',
  retry: 'Retry',
  empty: 'Nothing was used in this period.',
  /** The headline's three parts. */
  costPart: (cost: string) => cost,
  tokensPart: (tokens: string) => `${tokens} tokens`,
  turnsPart: (turns: number) => (turns === 1 ? '1 turn' : `${turns.toLocaleString('en-US')} turns`),
  decisionsPart: (requests: number) =>
    requests === 1 ? '1 decision request' : `${requests.toLocaleString('en-US')} decision requests`,
  lowerBound: 'at least',
  /** The one line that names models with no price, so their usage is never dropped. */
  unpriced: (names: string[]) =>
    names.length <= 3
      ? `No price for ${names.join(', ')}. Their tokens are counted, their cost is not.`
      : `No price for ${names.slice(0, 3).join(', ')} and ${names.length - 3} more. Their tokens are counted, their cost is not.`,
  aboutLabel: 'these figures',
  aboutHelp:
    'Costs are estimates from stored model prices. Deleted chats, subagents and decision models are counted.',
  aboutHelpNoCost: 'Deleted chats, subagents and decision models are counted.',
  columns: {
    name: (grouping: ReportGrouping) => GROUPINGS[grouping],
    tokens: 'Tokens',
    turns: 'Turns',
    cost: 'Cost',
  },
  unpricedCell: 'No price',
  notMetered: 'Not metered',
  /** Read by a screen reader in the Turns cell of a decision model's row, which is empty. */
  notTurns: 'Decision requests are not turns.',
  lowerBoundCell: (cost: number) => `≥ ${formatUsd(cost)}`,
  lowerBoundTitle: (cost: number) =>
    `At least ${formatUsd(cost)}. Some of this usage has no price.`,
  rowsNoun: (grouping: ReportGrouping) =>
    ({ model: 'models', provider: 'providers', chat: 'chats', day: 'days' })[grouping],
  export: 'Export',
  exportName: 'Export this table as CSV',
  exportTitle: 'Export usage',
  exported: (file: string) => `Saved ${file}`,
  exportFailed: 'The usage could not be saved.',
  openChat: (name: string) => `Open ${name}`,
  deletedChats: 'Deleted chats',
  deletedDetail: 'Kept for billing after the chats were deleted',
  withheldChats: 'Chats not shown',
  untitledChat: 'Untitled chat',
  scheduledRun: 'Scheduled run',
  subagentAlone: 'Subagent',
  includesSubagents: (count: number, cost: number | null) =>
    `Includes ${count === 1 ? '1 subagent' : `${count} subagents`}${cost != null ? `, ${formatUsd(cost)}` : ''}`,
  decisionModel: (requests: number) =>
    requests === 1
      ? 'Decision model, 1 request'
      : `Decision model, ${requests.toLocaleString('en-US')} requests`,
  decisionProvider: 'Decision models',
  unknownProvider: 'Provider not recorded',
  unknownDay: 'Date not recorded',
  /** Home's usage card: its way into the report. */
  homeLink: 'Cost report',
  homeLinkName: 'Open the usage and cost report',
  /** The same link while Show costs is off: it names no price. */
  homeLinkNoCost: 'Usage report',
  homeLinkNameNoCost: 'Open the usage report',
  homeCost: 'Cost',
  homeCostHelp: 'Estimated from stored model prices. Includes deleted chats and subagents.',
  /** The same help when part of the range has no price, and the figure reads `≥ $x`. */
  homeCostHelpPartial:
    'Estimated from stored model prices, so at least this much: some usage has no price. Includes deleted chats and subagents.',
} as const;
