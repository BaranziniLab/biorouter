import { InfoTip } from '../ui/info-tip';
import { creditHelp, type ItemCredit } from './credits';
import { CREDITS_COPY } from './copy';

/**
 * An item's credit where its row has room for one line only: the InfoTip glyph,
 * holding the credit line and the curator line (the owner's rule, 2026-11-27:
 * the curator once per shelf and in every detail, InfoTip and record, not on
 * every row). Nothing when the item has no known credit.
 *
 * The text is the catalog's, rendered by InfoTip as text, never as markup.
 */
export function CreditTip({
  credit,
  name,
  className,
}: {
  credit: ItemCredit | null;
  /** The item's name, for the glyph's accessible name. */
  name: string;
  className?: string;
}) {
  if (!credit) return null;
  return (
    <InfoTip
      label={CREDITS_COPY.tipLabel(name)}
      help={creditHelp(credit)}
      className={className}
      data-testid="credit-tip"
    />
  );
}

/**
 * An item's credit where a surface shows it as a line (a bundle's open area,
 * the Configure dialog): the line itself, muted, and the curator line in an
 * InfoTip beside it, the tier notice's form.
 */
export function CreditLine({
  credit,
  name,
  className,
}: {
  credit: ItemCredit | null;
  name: string;
  className?: string;
}) {
  if (!credit) return null;
  return (
    <p
      className={['text-supporting text-text-muted', className].filter(Boolean).join(' ')}
      data-credit-line=""
    >
      {credit.line}
      {credit.curator && (
        <>
          {' '}
          <InfoTip label={CREDITS_COPY.curatorLabel(name)} help={credit.curator} />
        </>
      )}
    </p>
  );
}
