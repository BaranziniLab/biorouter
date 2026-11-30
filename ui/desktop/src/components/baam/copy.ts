/**
 * Every visible string the two BAAM browse dialogs render, in one place.
 *
 * Tests import these rather than restating them, so a wording change is one
 * edit here and the assertions follow (Crew's `copy.ts` pattern; implementation
 * spec §1, copy rules). Sentence case, "Biorouter", the typographic ellipsis.
 *
 * Strings the registry or the installer own (`registry.ts`, `installCopy.ts`)
 * stay where they are: they are shared with other surfaces.
 */
export const MARKETPLACE_COPY = {
  /** The one visible line under a browse dialog's title. */
  subtitle: 'From the Biorouter marketplace',
  /** Placeholder of the search field. Its accessible name is per dialog. */
  searchPlaceholder: 'Search',
  loading: 'Loading catalog…',
  loadError: 'Could not load the marketplace catalog.',
  installed: 'Installed',
} as const;

export const BROWSE_EXTENSIONS_COPY = {
  title: 'Browse extensions',
  help: 'Add one extension at a time. Most ask for credentials during install.',
  searchLabel: 'Search extensions',
  empty: 'No extensions match your search.',
  add: 'Add',
  configure: 'Configure',
  /** The buttons' names: every row has one, so each says whose it is. The visible word stays short. */
  addNamed: (name: string) => `Add ${name}`,
  configureNamed: (name: string) => `Configure ${name}`,
} as const;

export const BROWSE_SKILLS_COPY = {
  title: 'Browse skills',
  help: 'Select as many skills as you like. Skills need no setup.',
  searchLabel: 'Search skills',
  empty: 'No skills match your search.',
  filterLabel: 'Category',
  all: 'All',
  /** The registry's three categories, as the filter chips and the group labels name them. */
  categories: {
    Core: 'Core skills',
    Developer: 'Developer & authoring',
    Biomedical: 'Biomedical analysis',
  },
  /** Fragments the install report joins to a row's name; the sentence around them is `installReport.ts`'s. */
  failedFallback: 'failed',
  installFailedFallback: 'installation failed',
  /** Counts ROWS, on purpose: a package is one box. */
  selectAll: (n: number) => `Select all (${n})`,
  clearSelection: 'Clear selection',
  selected: (n: number) => `${n} selected`,
  matches: 'Matches',
  cancel: 'Cancel',
  installing: 'Installing…',
} as const;

/**
 * The provenance and credits surfaces (`credits.ts`, `CreditTip.tsx`): the
 * credit text itself is the catalog's, word for word; only these labels are
 * the app's.
 */
export const CREDITS_COPY = {
  /** The InfoTip's subject: its accessible name is "About provenance and credits for {name}". */
  tipLabel: (name: string) => `provenance and credits for ${name}`,
  /** The curator InfoTip beside a visible credit line. */
  curatorLabel: (name: string) => `who curates ${name}`,
  /** The row menu item that opens an item's PROVENANCE.md in the side panel. */
  showProvenance: 'Show provenance',
} as const;
