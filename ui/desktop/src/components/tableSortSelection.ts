import { hasInvalidQuoteUnicode, type QuoteSource } from '../utils/quotedText';
import type { SortDirection } from '../utils/tableSort';
import { sanitizeUntrustedLabel, UNTRUSTED_LABEL_MAX_CHARS } from '../utils/untrustedText';

type SortControl = {
  button: HTMLButtonElement;
  name: string;
  column: number;
  direction: SortDirection;
};

// A matching class or aria-sort attribute alone is not proof that a preview
// contains an app-owned table. Only the mounted, active sort button registers.
const sortedTables = new WeakMap<HTMLTableElement, SortControl>();

export function sortedColumnRef(name: string, column: number, direction: SortDirection) {
  return (button: HTMLButtonElement | null) => {
    const table = button?.closest('table');
    if (!button || !table) return;
    const control = { button, name, column, direction };
    sortedTables.set(table, control);
    return () => {
      if (sortedTables.get(table) === control) sortedTables.delete(table);
    };
  };
}

function visibleControl(button: HTMLButtonElement) {
  if (
    !button.isConnected ||
    button.closest(
      '[hidden],[inert],[aria-hidden="true"],[data-preview-layer="outgoing"],[data-preview-open="false"]'
    )
  )
    return false;
  const view = button.ownerDocument.defaultView;
  if (!view) return false;
  for (let node: HTMLElement | null = button; node; node = node.parentElement) {
    const style = view.getComputedStyle(node);
    if (
      style.display === 'none' ||
      style.visibility === 'hidden' ||
      style.visibility === 'collapse' ||
      style.opacity === '0' ||
      style.contentVisibility === 'hidden'
    )
      return false;
  }
  return true;
}

export function selectionSort(root: HTMLElement | null, selected?: Range) {
  const selection = root?.ownerDocument.getSelection();
  if (!root || !selection || selection.isCollapsed || selection.rangeCount !== 1) return;
  const ancestor = (selected ?? selection.getRangeAt(0)).commonAncestorContainer;
  const table = (ancestor.nodeType === 1 ? (ancestor as Element) : ancestor.parentElement)?.closest(
    'table'
  );
  if (!table || !root.contains(table) || table.querySelector('table')) return;
  const control = sortedTables.get(table);
  if (!control) return;
  const { button, name, column, direction } = control;
  const sorted = table.tHead?.querySelectorAll('th[aria-sort]');
  if (
    sorted?.length !== 1 ||
    sorted[0] !== button.closest('th') ||
    sorted[0].getAttribute('aria-sort') !== direction ||
    !visibleControl(button)
  )
    return;

  // Never sample a row or any unselected cell. Fall back to the stable column
  // number when shortening a header could make two columns indistinguishable.
  const label = sanitizeUntrustedLabel(name.replace(/\s+/gu, ' '), 65);
  const columnName =
    !label || label.length > 64 || hasInvalidQuoteUnicode(name) ? `Column ${column}` : label;
  return `Sorted by ${columnName} (${direction})`;
}

export function sourceWithSort(source: QuoteSource, sort?: string): QuoteSource {
  // Preserve the existing invalid-Unicode rejection, including malformed text
  // beyond the part of the title that fits alongside the sort description.
  if (!sort || hasInvalidQuoteUnicode(source.title)) return source;
  const suffix = ' · ' + sort;
  const title = sanitizeUntrustedLabel(
    source.title,
    UNTRUSTED_LABEL_MAX_CHARS - suffix.length
  ).replace(/[\uD800-\uDBFF]$/u, '');
  return { ...source, title: (title || 'Selected text') + suffix };
}
