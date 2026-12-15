import type { UsageRange } from '../../utils/usageStats';

/**
 * Every string the usage surfaces show: Home's usage card and Settings > Usage
 * and cost (spec 3.9). The report's own words are in `report/copy.ts`. Tests import these rather than repeating them.
 *
 * Copy rules (spec section 1): sentence case, "chat", no dashes as
 * punctuation; an InfoTip is at most two full sentences.
 */

const days = (count: number) => (count === 1 ? '1 day' : `${count.toLocaleString('en-US')} days`);

/**
 * The one name for usage saved without a model: the report's and the ledger's `null` model
 * bucket (turns recorded before model attribution, or from a provider that reported no model).
 * Declared once here and read by every surface that lists usage by model: Home's usage card
 * (`homeUsageCopy.notRecorded`), the usage and cost report's model table (`rowName` in
 * report/costReportData.ts, and `modelLabel` in UsagePanel.tsx) and the composer's cost card (`modelLabel` in bottom_menu/ModelBreakdownTable.tsx,
 * through the re-export in bottom_menu/copy.ts). A second name for the same bucket reads as a second
 * bucket; `copy.test.ts` ties the three to this constant. Row keys keep `UNKNOWN_MODEL_LABEL`
 * (`hooks/useCostTracking.ts`), which no one reads.
 */
export const MODEL_NOT_RECORDED = 'Not recorded';

export const homeUsageCopy = {
  /** The card's region name. */
  region: 'Usage',
  tabsLabel: 'Usage view',
  overview: 'Overview',
  models: 'Models',
  /** The Models tab reads the billing report, whose scope differs from Overview. */
  modelsHelp: 'Includes deleted chats and subagents.',
  modelsEmpty: 'No model usage in this period.',
  other: 'Other',
  /** Usage the report holds without a model name: last row, and the tile when it is all there is. */
  notRecorded: MODEL_NOT_RECORDED,
  notRecordedHelp: 'Usage saved without a model name. The shares above count named models only.',
  rangeLabel: 'Time range',
  ranges: {
    '1y': { label: '1y', name: 'Last year' },
    '30d': { label: '30d', name: 'Last 30 days' },
    '7d': { label: '7d', name: 'Last 7 days' },
  } satisfies Record<UsageRange, { label: string; name: string }>,
  /** The loading card's status name; it shows no visible text. */
  loading: 'Loading usage activity',
  /** A figure that has not arrived yet. */
  pending: '…',
  none: 'None',
  chats: 'Chats',
  messages: 'Messages',
  messagesHelp:
    'Counts messages on days with a new chat or billed tokens, so this is a lower bound.',
  tokens: 'Tokens',
  tokensPartialHelp: 'Some days lack full token records, so this total is a lower bound.',
  tokensUnavailable: 'Unavailable',
  tokensUnavailableHelp: 'No trustworthy token total was recorded for this period.',
  activeDays: 'Active days',
  streak: 'Streak',
  favoriteModel: 'Favorite model',
  longestStreak: 'Longest streak',
  dayUnit: (count: number) => (count === 1 ? 'day' : 'days'),
  streakHelp: (longest: number) => `Longest in the last year: ${days(longest)}.`,
} as const;

export const settingsUsageCopy = {
  sectionTitle: 'Usage and cost',
  sectionHelp:
    'What Biorouter used and what it cost, across every chat, including deleted chats and subagents.',
  /** The same help when Settings > App > Show costs is off: it must not mention a price. */
  sectionHelpNoCost:
    'What Biorouter used, across every chat, including deleted chats and subagents.',
  rowLabel: 'This month',
  rowHelp: (month: string) =>
    `Estimated cost, billed tokens and model turns for ${month}, across all chats.`,
  rowHelpNoCost: (month: string) => `Billed tokens and model turns for ${month}, across all chats.`,
  details: 'Open report',
  /** The button's accessible name. */
  detailsName: 'Open the usage and cost report',
  loadError: 'Usage data could not be loaded. Check the backend connection and try again.',
  loadErrorStale: ' Showing the last loaded month-to-date figures.',
  /**
   * A `biorouter serve` browser, in place of the report and its limits (SD-8): the daemon gives
   * them only to a request that proves a person asked, which a browser never can, so the section
   * says where they are before anything is read. The cost card's `browserNote` is its sibling.
   */
  browserNote: 'Usage and limits are in the Biorouter desktop app.',
  /** The InfoTip beside {@link settingsUsageCopy.browserNote}: why. Names no price. */
  browserNoteWhy:
    "These totals and limits cover every chat, so reading them needs proof that a person is asking, which a browser can't give.",
  /** The InfoTip's name: "About usage in a browser". */
  browserNoteLabel: 'usage in a browser',
  retry: 'Retry',
  refreshing: 'Refreshing usage…',
} as const;

/**
 * Settings > Usage and cost's Limits group (`settings/usage/UsageLimitsRows.tsx`): the monthly limit
 * and the default limit per chat. Each is "No limit" until a person sets one, in dollars (the
 * default while the current model is priced) or tokens. Show costs off hides the month's dollar
 * spend, never the limit itself. A chat's own limit is set from the cost in its composer
 * (`USAGE_LIMIT_COPY` in bottom_menu/copy.ts).
 */
export const settingsLimitsCopy = {
  groupTitle: 'Limits',
  monthly: 'Monthly limit',
  monthlyHelp:
    'Stops every chat before its next model request once this month reaches it. Resets on the 1st, local time.',
  defaultPerChat: 'Default limit per chat',
  defaultPerChatHelp:
    "Applies to every chat without its own limit. Set a chat's own limit from the cost under its composer.",
  noLimit: 'No limit',
  /** A row's value before the first read of the month has answered. */
  pending: '…',
  change: 'Change',
  changeName: (label: string) => `Change ${label.toLowerCase()}`,
  amountLabel: (label: string) => `${label} amount`,
  /** The field's accessible name, which says the unit: "Monthly limit amount, in dollars". */
  amountName: (label: string, unit: string) => `${label} amount, in ${unit.toLowerCase()}`,
  unitLabel: 'Limit unit',
  dollars: 'Dollars',
  tokens: 'Tokens',
  save: 'Save',
  removeLimit: 'No limit',
  removeLimitName: (label: string) => `Remove the ${label.toLowerCase()}`,
  cancel: 'Cancel',
  invalidUsd: 'Enter an amount above $0.',
  invalidUsdPrecision: 'Use at most 4 decimal places, such as 0.0125.',
  invalidTokens: 'Enter a number of tokens above 0, such as 5m.',
  /** The dollar unit is chosen while the current model has no price. */
  unpricedDollar:
    'The current model has no price, so a dollar limit cannot stop it. Set a token limit instead.',
  /** The monthly limit's progress under its row: "$4.01 of $4.02 used this month". */
  monthUsed: (used: string, limit: string) => `${used} of ${limit} used this month`,
  monthUsedTokens: (used: number, limit: number) =>
    `${Math.round(used).toLocaleString()} of ${Math.round(limit).toLocaleString()} tokens used this month`,
  monthNear: 'This month is near its limit.',
  monthReached: 'The monthly limit is reached. Every chat is paused until it is raised or lifted.',
  saveFailed: 'The limit could not be saved. Try again.',
  needUser: 'Biorouter could not confirm this change came from you. Try again.',
  browserNote: 'Change limits in the Biorouter desktop app.',
} as const;
