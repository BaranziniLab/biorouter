import { shortcutText } from '../../shortcuts/format';
import { shortcutSystem } from '../../shortcuts/platform';
import { shortcut } from '../../shortcuts/registry';

/**
 * The words the shared primitives say themselves (spec 2.6, copy rules in section 1).
 *
 * Every string a primitive renders on its own lives here, so a test reads the same text the
 * component shows. A caller's own words (a row's label, an InfoTip's help) stay with the caller.
 */

/** Whether the person's keyboard has ⌘, for the words that name the find shortcut. */
export const isMacPlatform = (): boolean => shortcutSystem() === 'mac';

const findKey = (mac: boolean): string =>
  shortcutText(shortcut('find.open'), mac ? 'mac' : 'linux', 'desktop') ?? '';

export const uiCopy = {
  /** The InfoTip trigger's accessible name. */
  infoTipName: (label: string) => `About ${label}`,
  /** The `⋯` button that opens a row's menu. */
  moreActions: 'More actions',
  /** The list filter's placeholder (History overrides it with `searchHistory`). */
  filter: 'Filter',
  /** History's placeholder for the same field. */
  searchHistory: 'Search history',
  /** The find shortcut as the person's platform spells it. */
  findShortcut: (mac: boolean = isMacPlatform()) => findKey(mac),
  /** The filter field's tooltip: its name and its shortcut. */
  filterTooltip: (label: string = 'Filter', mac: boolean = isMacPlatform()) =>
    `${label} · ${findKey(mac)}`,
  /** A spinner's default spoken name, when it carries one. */
  loading: 'Loading…',
  /** A confirmation's button while the action it confirms is running. */
  processing: 'Processing…',
  /** The badge on something that ships with the app. */
  builtIn: 'Built-in',
  /** That badge's default help, read from its InfoTip. */
  builtInHelp: 'Part of Biorouter. It can be turned off but not deleted.',
} as const;
