import { useEffect, useMemo, useState } from 'react';
import type { ProviderDetails } from '../../../api';
import {
  arrangeProviders,
  foldProviders,
  foldedProviders,
  isSetUp,
  type ProviderFold,
} from './providerFold';
import type { OrderedProviderGroup } from './providerOrdering';

export interface ProviderSectionRows {
  /** The rows to draw, in order. */
  rows: readonly ProviderDetails[];
  total: number;
  /** Folding would hide something, so the section draws its **Show all**. */
  foldable: boolean;
  expanded: boolean;
}

/**
 * The catalog's folded sections for one visit.
 *
 * ⚠ A row never moves under the pointer. The order is taken once, when the catalog has settled
 * (`ready`), and kept until it unmounts: a provider set up meanwhile keeps its place, and stays
 * drawn when the section is folded again. The next visit arranges them afresh.
 */
export function useProviderFolds({
  groups,
  inUse,
  ready,
  holdsRow,
}: {
  groups: readonly OrderedProviderGroup[];
  /** The providers Biorouter starts on now (new chats, workers, Crew tasks). */
  inUse: ReadonlySet<string>;
  ready: boolean;
  /** The row has something of the person's open: its panel, its name's editor, its confirm. */
  holdsRow: (provider: ProviderDetails) => boolean;
}) {
  const arranged = useMemo(() => {
    const folds: Record<string, ProviderFold> = {};
    for (const group of groups) {
      for (const section of group.sections) {
        // An empty section is a list that has not arrived, not an order to keep.
        if (section.providers.length === 0) continue;
        folds[`${group.key}/${section.key}`] = foldProviders(section.providers, inUse);
      }
    }
    return folds;
  }, [groups, inUse]);

  const [folds, setFolds] = useState<Readonly<Record<string, ProviderFold>>>({});
  useEffect(() => {
    if (!ready) return;
    // What is already fixed wins; only a section not seen before is added.
    setFolds((current) =>
      Object.keys(arranged).every((key) => key in current) ? current : { ...arranged, ...current }
    );
  }, [arranged, ready]);

  const [expanded, setExpandedKeys] = useState<ReadonlySet<string>>(() => new Set());
  // The rows that held something when their section was folded: closing it later must not take the
  // row away from under the pointer.
  const [kept, setKept] = useState<ReadonlySet<string>>(() => new Set());

  const sectionRows = (key: string, providers: readonly ProviderDetails[]): ProviderSectionRows => {
    const fold = folds[key] ?? arranged[key] ?? foldProviders(providers, inUse);
    const all = arrangeProviders(providers, fold.order);
    const folded = foldedProviders(
      all,
      fold,
      (provider) =>
        inUse.has(provider.name) ||
        isSetUp(provider) ||
        kept.has(provider.name) ||
        holdsRow(provider)
    );
    const open = expanded.has(key);
    return {
      rows: open ? all : folded,
      total: all.length,
      foldable: folded.length < all.length,
      expanded: open,
    };
  };

  const setExpanded = (key: string, providers: readonly ProviderDetails[], open: boolean) => {
    if (!open) {
      const holding = providers.filter(holdsRow).map((provider) => provider.name);
      setKept((current) => new Set([...current, ...holding]));
    }
    setExpandedKeys((current) => {
      const next = new Set(current);
      if (open) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  return { sectionRows, setExpanded };
}
