import { useMemo, useRef, useState } from 'react';
import type { ModelRow } from '../../api';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/Checkbox';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { ProviderLine, lineFor } from './ProviderLine';
import { checkAllCopy, modelsPageCopy } from './copy';
import { tierWords } from './tierWords';
import './models.css';

/**
 * Keeps the popover clear of the 44px window-drag band, as every popover under a band does
 * (`TOOLS_POPOVER_COLLISION_PADDING`'s top): a control under the drag rect takes no clicks.
 */
export const CHECK_ALL_COLLISION_PADDING = { top: 52, right: 8, bottom: 8, left: 8 } as const;

/** The rows Check all offers: set up, and not left out by the daemon (busy, not loaded, private). */
export function checkAllCandidates(rows: readonly ModelRow[]): ModelRow[] {
  return rows.filter((row) => row.state !== 'not_set_up' && !row.left_out_of_check_all);
}

/** The set-up rows the daemon leaves out of Check all, each with its reason. */
export function checkAllLeftOut(rows: readonly ModelRow[]): ModelRow[] {
  return rows.filter((row) => row.state !== 'not_set_up' && Boolean(row.left_out_of_check_all));
}

export interface CheckAllPopoverProps {
  rows: readonly ModelRow[];
  /** Start one job over the ids the person left checked. */
  onCheck: (targets: string[]) => void;
  disabled?: boolean;
}

/**
 * The band's **Check all** (models page design, "Check all"). It always opens this popover first,
 * because one click sends many keys to many addresses and costs a little on each paid provider:
 * one checkbox per set-up target, checked by default, with its tier and institution (one flat
 * list mixes Public, institutional and local rows, and no tab says which is which), its address
 * and any warning line; the cost line; the rows left out and why; **Check** and **Cancel**, with
 * Cancel focused so Enter does not send by accident. Check posts the ids still checked, never
 * "everything".
 */
export function CheckAllPopover({ rows, onCheck, disabled = false }: CheckAllPopoverProps) {
  const [open, setOpen] = useState(false);
  const candidates = useMemo(() => checkAllCandidates(rows), [rows]);
  const leftOut = useMemo(() => checkAllLeftOut(rows), [rows]);
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(new Set());
  const cancelRef = useRef<HTMLButtonElement>(null);

  const chosen = candidates.filter((row) => !unchecked.has(row.id)).map((row) => row.id);

  const onOpenChange = (next: boolean) => {
    // Every opening starts with every target checked: a box unchecked last time is not a setting.
    if (next) setUnchecked(new Set());
    setOpen(next);
  };

  const toggle = (id: string, checked: boolean) =>
    setUnchecked((current) => {
      const next = new Set(current);
      if (checked) next.delete(id);
      else next.add(id);
      return next;
    });

  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={disabled}
          data-testid="models-check-all"
        >
          {modelsPageCopy.checkAll}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        side="bottom"
        align="end"
        sideOffset={8}
        collisionPadding={CHECK_ALL_COLLISION_PADDING}
        className="br-check-all-popover"
        aria-label={checkAllCopy.title}
        data-testid="models-check-all-popover"
        data-setting-exempt="chooses what one check covers, not a setting"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          cancelRef.current?.focus();
        }}
      >
        <p className="br-check-all-popover__title">{checkAllCopy.title}</p>
        {candidates.length > 0 ? (
          <ul className="br-check-all-popover__list" aria-label={checkAllCopy.listLabel}>
            {candidates.map((row) => {
              const id = `check-all-${row.id.replace(/[^a-zA-Z0-9_-]/g, '-')}`;
              return (
                <li key={row.id} className="br-check-all-popover__item">
                  <Checkbox
                    id={id}
                    checked={!unchecked.has(row.id)}
                    onChange={(event) => toggle(row.id, event.target.checked)}
                    data-testid={`models-check-all-item-${row.id}`}
                  />
                  <label htmlFor={id} className="br-check-all-popover__label">
                    <span className="br-check-all-popover__name">{row.display_name}</span>
                    <ProviderLine
                      {...lineFor(row.destination)}
                      tier={tierWords(row)}
                      testId={`models-check-all-line-${row.id}`}
                    />
                  </label>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="br-check-all-popover__empty">{checkAllCopy.nothing}</p>
        )}
        <p className="br-check-all-popover__cost" data-testid="models-check-all-cost">
          {checkAllCopy.cost}
        </p>
        {leftOut.length > 0 ? (
          <div className="br-check-all-popover__left-out" data-testid="models-check-all-left-out">
            <p className="br-check-all-popover__subhead">{checkAllCopy.leftOut}</p>
            <ul>
              {leftOut.map((row) => (
                <li key={row.id} data-testid={`models-check-all-left-out-${row.id}`}>
                  {row.display_name}: {row.left_out_of_check_all}
                </li>
              ))}
            </ul>
          </div>
        ) : null}
        <div className="br-check-all-popover__actions">
          <Button
            ref={cancelRef}
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => setOpen(false)}
            data-testid="models-check-all-cancel"
          >
            {checkAllCopy.cancel}
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={chosen.length === 0}
            onClick={() => {
              setOpen(false);
              onCheck(chosen);
            }}
            data-testid="models-check-all-confirm"
          >
            {checkAllCopy.check}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
