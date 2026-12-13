export type TableCell = string | number | boolean | null;
export type SortDirection = 'ascending' | 'descending';

const naturalOrder = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

export function compareTableCells(a: TableCell, b: TableCell, direction: SortDirection) {
  if (a === null || b === null) return Number(a === null) - Number(b === null);
  const order =
    typeof a === 'number' && typeof b === 'number'
      ? a - b
      : typeof a === typeof b
        ? naturalOrder.compare(String(a), String(b))
        : naturalOrder.compare(typeof a, typeof b);
  return direction === 'ascending' ? order : -order;
}
