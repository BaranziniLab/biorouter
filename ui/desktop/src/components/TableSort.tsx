import { useMemo, useState, type ReactNode } from 'react';
import { compareTableCells, type SortDirection } from '../utils/tableSort';
import { isMissingCell } from './artifacts/artifactUtils';
import { ArrowDown, ArrowUp } from './icons/app-icons';
import { sortedColumnRef } from './tableSortSelection';
import './TableSort.css';

type Sort = { column: number; direction: SortDirection; source: string[][] };

// Read only whole numeric tokens. Keep identifiers, inequalities and other units
// intact for the natural text comparison.
function sortValue(raw: string) {
  const text = raw.trim();
  if (isMissingCell(text)) return null;
  if (!/^[-+−]?(?:(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?%?$/.test(text))
    return text;
  const number = Number(text.replace(/,/g, '').replace('−', '-').replace(/%$/, ''));
  if (!Number.isFinite(number)) return text;
  return text.endsWith('%') ? number / 100 : number;
}

export type QuotedColumn = 'name' | 'number';

export function useTableSort(
  columns: string[],
  rows: string[][],
  quotedColumn: QuotedColumn = 'name'
) {
  const [sort, setSort] = useState<Sort>();
  // The preview can switch files without remounting the viewer.
  const current = sort?.source === rows ? sort : undefined;
  const order = useMemo(() => {
    const indexes = rows.map((_, index) => index);
    if (current) {
      const keys = rows.map((row) => sortValue(row[current.column] ?? ''));
      indexes.sort((a, b) => compareTableCells(keys[a], keys[b], current.direction));
    }
    return indexes;
  }, [rows, current]);

  const headings = useMemo(() => {
    if (rows.length < 2) return [];
    const counts = new Map<string, number>();
    for (const label of columns) counts.set(label, (counts.get(label) ?? 0) + 1);
    return columns.map((label, index) => {
      const direction = current?.column === index ? current.direction : undefined;
      const next = !direction ? 'ascending' : direction === 'ascending' ? 'descending' : undefined;
      const Icon = direction === 'descending' ? ArrowDown : ArrowUp;
      const name = !label.trim()
        ? `Column ${index + 1}`
        : counts.get(label) === 1
          ? label
          : `${label} (column ${index + 1})`;
      // A local file's header may itself be private. Keep it on the visible
      // control but never register it as metadata for a selected passage.
      const quoteLabel = quotedColumn === 'number' ? `Column ${index + 1}` : name;
      const action = next ? `Sort by ${name} ${next}` : 'Restore original row order';
      return {
        props: { 'aria-label': name, 'aria-sort': direction },
        /** The column's name, with the arrow that stands in the gap beside it. */
        named: (children: ReactNode) => (
          <span className="br-table-head">
            {children}
            <button
              type="button"
              ref={direction ? sortedColumnRef(quoteLabel, index + 1, direction) : undefined}
              className="br-table-sort"
              aria-label={action}
              title={action}
              onClick={() =>
                setSort(next ? { source: rows, column: index, direction: next } : undefined)
              }
            >
              <Icon size={12} aria-hidden="true" />
            </button>
          </span>
        ),
      };
    });
  }, [columns, rows, current, quotedColumn]);

  return { order, headings };
}
