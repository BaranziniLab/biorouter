import './marketplace.css';
import * as React from 'react';
import { ModalShell } from '../ModalShell';
import { Input } from '../ui/input';
import { Skeleton } from '../ui/skeleton';
import { InfoTip, isTheRowsOwnClick } from '../ui/info-tip';
import { TruncatedLine } from '../ui/truncated-line';
import { Search } from '../icons/app-icons';
import { cn } from '../../utils';
import { catalogFreshnessLine } from './registry';
import { MARKETPLACE_COPY } from './copy';
import { focusFieldOnOpen } from './focusFieldOnOpen';
import { CreditTip } from './CreditTip';
import type { ItemCredit } from './credits';

/**
 * The one shell both BAAM browse dialogs render through (implementation spec
 * §3.11, contract of WS-SKILLS).
 *
 * `BrowseExtensionsModal` and `BrowseSkillsModal` were near copies of one
 * hand-built dialog: a 720px width off the modal ladder, a header with a
 * paragraph of instructions, a raw `<input>`, rows drawn as boxed cards with an
 * icon tile and a tag row, and a footer that only held Close. This shell owns
 * everything the two share, once:
 *
 * - `ModalShell size="lg"` (640px), anchored at the top so the dialog grows
 *   downward and never re-centres under the pointer while a search narrows the
 *   list. The list keeps a floor height (`marketplace.css`) for the same reason.
 * - One visible line under the title, "From the Biorouter marketplace", plus the
 *   catalog's freshness when it is not live (§10.2: a last-good catalog is
 *   dated, not dismissed as offline). The dialog's own instructions sit in an
 *   InfoTip beside it, linked as a description so a screen reader hears them.
 * - The search field: the `Input` primitive with a leading glyph, placeholder
 *   "Search", named by `searchLabel`.
 * - The list states: skeleton rows while loading, one error line, one empty
 *   line. Nothing else is visible text.
 *
 * Rows are flat (`MarketplaceRow`): no icon tile, no tag row, the description
 * clamped to one line, and the item's credit in an InfoTip after the text.
 * Groups are `MarketplaceSection`s with a caps label and a count.
 */
export type MarketplaceStatus = 'loading' | 'error' | 'ready';

export interface MarketplaceDialogProps {
  /** "Browse extensions" / "Browse skills". */
  title: string;
  /** The dialog's instructions, one or two short sentences, shown in the help tip. */
  help: string;
  /** From `loadRegistry`: a live catalog shows no freshness clause. */
  live: boolean;
  fetchedAt?: string;
  /** The search text, owned by the caller (it ranks the rows). */
  search: string;
  onSearchChange: (value: string) => void;
  /** Accessible name of the search field ("Search extensions"). */
  searchLabel: string;
  status: MarketplaceStatus;
  /** Ready, and nothing to show: renders `emptyText` in place of the list. */
  empty?: boolean;
  emptyText: string;
  /** A row under the search field: filter chips, "Select all". */
  toolbar?: React.ReactNode;
  /** The action row. Omit it for a dialog whose only action would be Close. */
  footer?: React.ReactNode;
  /** Work in flight: the dialog cannot be dismissed and loses its ×. */
  busy?: boolean;
  onClose: () => void;
  /** The list: `MarketplaceSection`s or bare `MarketplaceRow`s. */
  children?: React.ReactNode;
}

export function MarketplaceDialog({
  title,
  help,
  live,
  fetchedAt,
  search,
  onSearchChange,
  searchLabel,
  status,
  empty = false,
  emptyText,
  toolbar,
  footer,
  busy = false,
  onClose,
  children,
}: MarketplaceDialogProps) {
  const freshness = catalogFreshnessLine({ live, fetchedAt });
  const searchRef = React.useRef<HTMLInputElement>(null);

  return (
    <ModalShell
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      size="lg"
      purpose={busy ? 'required' : 'info'}
      anchor="top"
      // First focus lands in the search box. Not `autoFocus`: with focus already inside, Radix
      // never announces the open, the dialog never records which control opened it, and Escape
      // leaves focus on the page (see `focusFieldOnOpen`).
      onOpenAutoFocus={focusFieldOnOpen(searchRef)}
      title={title}
      subtitle={
        <span className="inline-flex flex-wrap items-center gap-x-1">
          <span>
            {MARKETPLACE_COPY.subtitle}
            {freshness && <span className="text-text-subtle"> · {freshness}</span>}
          </span>
          <InfoTip label={title.toLowerCase()} help={help} />
        </span>
      }
      footer={footer}
      className="br-marketplace-dialog"
      bodyClassName="flex min-h-0 flex-1 flex-col"
    >
      <div className="flex flex-none flex-col gap-3 pb-3">
        <div className="relative">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2 top-1/2 h-4 w-4 -translate-y-1/2 text-text-muted"
          />
          <Input
            ref={searchRef}
            type="text"
            value={search}
            onChange={(event) => onSearchChange(event.target.value)}
            placeholder={MARKETPLACE_COPY.searchPlaceholder}
            aria-label={searchLabel}
            className="pl-8"
          />
        </div>
        {toolbar}
      </div>

      <div
        className={cn(
          // `br-rows-flat`: rows are told apart by space and the hover wash, not a
          // line under each (R-27); the list's own top edge, where it scrolls
          // under the search and the chips, stays.
          'br-marketplace-list br-rows-flat',
          footer == null && 'br-marketplace-list--to-edge'
        )}
        data-testid="marketplace-list"
      >
        {status === 'error' ? (
          <p role="alert" className="br-marketplace-state text-body text-text-danger">
            {MARKETPLACE_COPY.loadError}
          </p>
        ) : status === 'loading' ? (
          <div className="biorouter-list-shell">
            <span role="status" className="sr-only">
              {MARKETPLACE_COPY.loading}
            </span>
            <MarketplaceRowSkeleton />
            <MarketplaceRowSkeleton />
            <MarketplaceRowSkeleton />
          </div>
        ) : empty ? (
          <p className="br-marketplace-state text-body text-text-muted">{emptyText}</p>
        ) : (
          children
        )}
      </div>
    </ModalShell>
  );
}

export interface MarketplaceSectionProps {
  /** The group's name, sentence case; the caps style uppercases it. */
  label: string;
  count: number;
  children: React.ReactNode;
}

/** One group of rows under a caps label carrying its count ("Core skills 4"). */
export function MarketplaceSection({ label, count, children }: MarketplaceSectionProps) {
  return (
    <section className="br-marketplace-section">
      <h3 className="br-marketplace-section-label text-caps text-text-muted">
        {label} <span className="tabular-nums">{count}</span>
      </h3>
      <div className="biorouter-list-shell">{children}</div>
    </section>
  );
}

export interface MarketplaceRowProps {
  /**
   * `label` for a row whose whole surface toggles its `leading` checkbox (Browse
   * skills): the checkbox sits in a `label`, and a press anywhere else on the row
   * but a control clicks it. `div` for a row whose action is a trailing button
   * (Browse extensions).
   */
  as?: 'div' | 'label';
  /** The entry's name. Rendered in a `span[data-marketplace-title]`. */
  title: string;
  /** Badges after the name: privacy, "Installed". */
  badges?: React.ReactNode;
  /** A short muted fact after the badges: organization · version, or the type. */
  meta?: React.ReactNode;
  /** The second line, clamped to one line; while it is cut off a tooltip holds the whole of it. */
  description?: string;
  /**
   * Where the item came from and who made it (`credits.ts`), drawn as an InfoTip
   * on the name's line, after the meta (or the badges). Omitted or null until the
   * credits arrive, or for an item the catalog has no line for.
   */
  credit?: ItemCredit | null;
  /** A control before the text (the selection checkbox). */
  leading?: React.ReactNode;
  /** Actions at the trailing edge. */
  trailing?: React.ReactNode;
  /** Dims nothing; only drops the pointer affordance of a `label` row. */
  disabled?: boolean;
  'data-testid'?: string;
}

export function MarketplaceRow({
  as = 'div',
  title,
  badges,
  meta,
  description,
  credit,
  leading,
  trailing,
  disabled = false,
  'data-testid': testId,
}: MarketplaceRowProps) {
  // ⚠ The row is always a `div`, and in a row that toggles its checkbox the `label` holds the
  // checkbox alone. The credit InfoTip is a button on the name's line, where it sits on every
  // other credit surface, and an InfoTip never sits inside a `label` (`ui/info-tip.tsx`). So
  // the rest of the surface reaches the checkbox through the row's own click, which clicks the
  // box and leaves a press on a control (the box itself, the glyph) or on an open tip alone.
  const toggles = as === 'label';
  const onRowClick = (event: React.MouseEvent<HTMLDivElement>) => {
    if (disabled || !isTheRowsOwnClick(event)) return;
    event.currentTarget.querySelector<HTMLInputElement>('input[type="checkbox"]')?.click();
  };
  const Leading = toggles ? 'label' : 'span';
  return (
    <div
      className={cn(
        'biorouter-list-row br-marketplace-row flex items-center gap-3 px-3 py-2',
        toggles && !disabled && 'cursor-pointer'
      )}
      data-marketplace-row=""
      data-disabled={disabled ? '' : undefined}
      data-testid={testId}
      onClick={toggles ? onRowClick : undefined}
    >
      {leading != null && <Leading className="br-marketplace-leading">{leading}</Leading>}
      <MarketplaceRowText
        as={as}
        title={title}
        badges={badges}
        meta={meta}
        description={description}
        credit={credit}
      />
      {trailing != null && <span className="flex shrink-0 items-center gap-2">{trailing}</span>}
    </div>
  );
}

function MarketplaceRowText({
  as,
  title,
  badges,
  meta,
  description,
  credit,
}: Pick<MarketplaceRowProps, 'as' | 'title' | 'badges' | 'meta' | 'description' | 'credit'>) {
  return (
    <span className="flex min-w-0 flex-1 flex-col">
      <span className="flex min-w-0 items-center gap-2">
        <span data-marketplace-title="" className="min-w-0 truncate text-label text-text-default">
          {title}
        </span>
        {badges}
        {meta != null && meta !== '' && (
          <span
            data-marketplace-meta=""
            className="min-w-0 truncate text-supporting text-text-muted"
          >
            {meta}
          </span>
        )}
        <CreditTip credit={credit ?? null} name={title} className="shrink-0" />
      </span>
      {/* One line, and the clipped end a hover away (`TruncatedLine`): the registry's
            sentence was cut off with nowhere to read the rest. No Tab stop in a `label` row,
            where the row is already the control. */}
      {description && (
        <TruncatedLine
          text={description}
          focusable={as !== 'label'}
          className="text-supporting text-text-muted"
        />
      )}
    </span>
  );
}

function MarketplaceRowSkeleton() {
  return (
    <div className="biorouter-list-row flex items-center gap-3 px-3 py-2" aria-hidden>
      <div className="min-w-0 flex-1">
        <Skeleton className="h-4 w-40" />
        <Skeleton className="mt-1.5 h-3 w-72 max-w-full" />
      </div>
    </div>
  );
}

export default MarketplaceDialog;
