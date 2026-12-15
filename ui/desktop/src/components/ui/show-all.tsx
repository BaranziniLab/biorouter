import { ChevronDown } from '../icons/app-icons';
import { Button } from './button';
import './show-all.css';

/** A fold must hide at least this many rows, or its control costs more room than it saves. */
export const MIN_FOLDED_ROWS = 3;

/**
 * How many rows of a long list to draw while it is folded: `shown`, or every row when folding
 * would hide fewer than {@link MIN_FOLDED_ROWS}. The one rule behind every list that opens on what
 * matters and keeps the rest one click away (the library pages, the Models page's providers).
 */
export function foldedCount(total: number, shown: number): number {
  return total - shown >= MIN_FOLDED_ROWS ? shown : total;
}

export interface ShowAllProps {
  /** Every row the list holds, drawn or not. */
  total: number;
  expanded: boolean;
  onExpandedChange: (expanded: boolean) => void;
  /** The plural noun, when the list's heading does not already name the rows ("providers"). */
  noun?: string;
  /** The id of the list this control opens. */
  controls?: string;
  testId?: string;
}

/**
 * The one control under a folded list: "Show all 23 providers", then "Show fewer". Draw it only
 * when {@link foldedCount} hides something.
 */
export function ShowAll({
  total,
  expanded,
  onExpandedChange,
  noun,
  controls,
  testId,
}: ShowAllProps) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      className="br-show-all"
      aria-expanded={expanded}
      aria-controls={controls}
      data-testid={testId}
      onClick={() => onExpandedChange(!expanded)}
    >
      {expanded ? 'Show fewer' : ['Show all', total, noun].filter(Boolean).join(' ')}
      <ChevronDown aria-hidden />
    </Button>
  );
}
