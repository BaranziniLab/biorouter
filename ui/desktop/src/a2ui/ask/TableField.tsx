import { useId, useMemo, useRef, useState, type MouseEvent } from 'react';
import { Input } from '../../components/ui/input';
import { record } from '../data';
import { tableOf } from './ask';
import { Mark } from './Options';
import type { FieldProps } from './types';

/** Rows past which the table scrolls inside, and past which it has a box to find one. */
const FITS = 7;
const FIND_ABOVE = 10;

/** A number, with a short unit or none. A day is not one. */
const NUMBER = /^[-+\u2212]?\d[\d,]*(?:\.\d+)?(?:e[-+]?\d+)?(?: ?(?:%|[a-zµ]{1,5}))?$/i;

type Cells = Record<string, Record<string, string>>;

/** Rows to pick, named by their first column, or cells to fix. */
export function TableField({
  field,
  value,
  change,
  describedBy,
  labelledBy,
}: FieldProps<string[] | Cells> & { labelledBy?: string }) {
  const { columns, rows, edit } = useMemo(() => tableOf(field), [field]);
  const picking = !edit.length;
  const picked = useMemo(() => new Set(Array.isArray(value) ? value : []), [value]);
  const cells: Cells = !picking && record(value) ? (value as Cells) : {};
  const [find, setFind] = useState('');
  const group = useId();
  const anchor = useRef<string | null>(null);

  // The suggested rows come first when the table scrolls, so none is picked out of sight. The order
  // is the one it opened with: a row never moves while the person picks.
  const ordered = useMemo(() => {
    const first = new Set(Array.isArray(field.value) ? field.value.map(String) : []);
    if (!picking || rows.length <= FITS || !first.size) return rows;
    return [
      ...rows.filter(([name]) => first.has(name)),
      ...rows.filter(([name]) => !first.has(name)),
    ];
  }, [field, picking, rows]);
  const numeric = useMemo(
    () =>
      columns.map((_, at) => {
        const filled = rows.map((row) => row[at]).filter(Boolean);
        return at > 0 && filled.length > 0 && filled.every((cell) => NUMBER.test(cell));
      }),
    [columns, rows]
  );

  const wanted = find.trim().toLowerCase();
  const shown = wanted
    ? ordered.filter((row) => row.some((cell) => cell.toLowerCase().includes(wanted)))
    : ordered;
  const names = shown.map(([name]) => name);
  const on = names.filter((name) => picked.has(name)).length;
  const all = on > 0 && on === names.length;

  const put = (wantedRows: string[], chosen: boolean) => {
    const next = new Set(picked);
    for (const name of wantedRows) {
      if (chosen) next.add(name);
      else next.delete(name);
    }
    change(rows.map(([name]) => name).filter((name) => next.has(name)));
  };
  const toggle = (name: string, run: boolean) => {
    const from = run && anchor.current !== null ? names.indexOf(anchor.current) : -1;
    const to = names.indexOf(name);
    anchor.current = name;
    const [start, end] = from < 0 ? [to, to] : [Math.min(from, to), Math.max(from, to)];
    put(names.slice(start, end + 1), !picked.has(name));
  };
  /** The whole row is the target, unless the person is selecting its words. */
  const pressRow = (event: MouseEvent<HTMLTableRowElement>, name: string) => {
    if ((event.target as HTMLElement).closest('label')) return;
    if (window.getSelection()?.toString()) return;
    toggle(name, event.shiftKey);
  };
  const write = (name: string, column: string, text: string) =>
    change({ ...cells, [name]: { ...cells[name], [column]: text } });

  return (
    <div
      className="br-ask-table"
      data-pick={picking ? '' : undefined}
      data-edit={picking ? undefined : ''}
    >
      {rows.length > FIND_ABOVE && (
        <Input
          className="br-ask-find"
          type="search"
          value={find}
          placeholder="Find a row"
          aria-label="Find a row"
          onChange={(event) => setFind(event.target.value)}
        />
      )}
      <div className="br-ask-table-scroll">
        <table aria-labelledby={labelledBy} aria-describedby={describedBy}>
          <thead>
            <tr>
              {picking && (
                <th>
                  <label>
                    <input
                      type="checkbox"
                      aria-label={wanted ? 'Pick all rows found' : 'Pick all rows'}
                      checked={all}
                      ref={(node) => {
                        if (node) node.indeterminate = on > 0 && !all;
                      }}
                      disabled={!names.length}
                      onChange={() => put(names, !all)}
                    />
                    <Mark some={on > 0 && !all} />
                  </label>
                </th>
              )}
              {columns.map((column, at) => (
                <th key={at} scope="col" className={numeric[at] ? 'num' : undefined}>
                  {column}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {shown.map((row) => (
              <tr
                key={row[0]}
                onClick={picking ? (event) => pressRow(event, row[0]) : undefined}
                onMouseDown={(event) => {
                  // Shift and a click pick a run here; the page would select its words.
                  if (picking && event.shiftKey) event.preventDefault();
                }}
              >
                {picking && (
                  <td>
                    <label>
                      <input
                        type="checkbox"
                        name={group}
                        aria-label={row[0]}
                        checked={picked.has(row[0])}
                        // `click`, not `change`: only it says whether Shift was held. Space is a
                        // click here too.
                        onClick={(event) => toggle(row[0], event.shiftKey)}
                        onChange={() => {}}
                      />
                      <Mark />
                    </label>
                  </td>
                )}
                {row.map((cell, at) => {
                  const column = columns[at];
                  return (
                    <td key={at} className={numeric[at] ? 'num' : undefined}>
                      {edit.includes(column) ? (
                        <Input
                          className="br-ask-cell"
                          value={cells[row[0]]?.[column] ?? cell}
                          size={Math.max(4, (cells[row[0]]?.[column] ?? cell).length)}
                          maxLength={60}
                          aria-label={`${column} for ${row[0]}`}
                          onChange={(event) => write(row[0], column, event.target.value)}
                        />
                      ) : (
                        cell
                      )}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
        {!shown.length && <p className="br-ask-note">No row matches.</p>}
      </div>
    </div>
  );
}
