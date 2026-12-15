import {
  useCallback,
  useContext,
  useId,
  useMemo,
  useState,
  type ChangeEvent,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { Prism as SyntaxHighlighter } from 'react-syntax-highlighter';
import { normalizeCodeLanguage } from '../../components/artifacts/artifactUtils';
import { ArrowDown, ArrowUp } from '../../components/icons/app-icons';
import {
  scrollRegionProps,
  useOverflowsSideways,
} from '../../components/transcript/useOverflowsSideways';
import { Button } from '../../components/ui/button';
import { Checkbox } from '../../components/ui/Checkbox';
import { Input } from '../../components/ui/input';
import { useResolvedTheme, useThemeFamily } from '../../contexts/ThemeContext';
import {
  CODE_FONT_FAMILY,
  CODE_FONT_SIZE,
  CODE_LINE_HEIGHT,
  codeThemesByFamily,
} from '../../styles/codeTheme';
import {
  compareTableCells as compare,
  type TableCell as Cell,
  type SortDirection,
} from '../../utils/tableSort';
import { safeKey } from '../data';
import { FigurePlaceContext } from '../figurePlace';
import type { Component, ScientificProps } from '../protocol';
import { filterDetails, inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import { useLook, usePartStyle, type MarkStyle } from './useLook';
import './DataTools.css';

type Sort = { column: number; direction: SortDirection };
type Frame = { columns: string[]; rows: Cell[][] };
type Field = {
  name: string;
  label: string;
  type: 'text' | 'number' | 'select' | 'boolean';
  value?: string | number | boolean;
  options?: string[];
  min?: number;
  max?: number;
  required?: boolean;
};
type ActionProps = Pick<ScientificProps, 'ask' | 'readOnly'>;

// A data update can replace a row under the same surface and component IDs.
// Reset local edits and selections on a semantic change, not on a parent render.
function useRevision(data: unknown) {
  const signature = JSON.stringify(data);
  const [previous, setPrevious] = useState({ signature, revision: 0 });
  if (signature === previous.signature) return previous.revision;
  const revision = previous.revision + 1;
  setPrevious({ signature, revision });
  return revision;
}

const MAX_SELECTION = 10;
const fitsDraft = (context: object) => JSON.stringify(context).length <= 1900;

/** A page of rows in the answer and in the side panel, and the rows a table has before it is worth a filter. */
const PAGE_ROWS = { chat: 12, panel: 50 };
const LONG_TABLE = 13;
/** Words up to this long stay on one line. A column with longer ones wraps and takes the room that is left. */
const LONG_WORDS = 32;
/** Names longer than this wrap between words where the table is as narrow as a phone. */
const LONG_NAME = 12;

export function DataFrameViewer({ component, ...actions }: ScientificProps) {
  const { columns, rows } = component;
  const revision = useRevision([columns, rows, actions.readOnly]);
  if (
    !Array.isArray(columns) ||
    !columns.length ||
    columns.length > 256 ||
    !columns.every((column) => typeof column === 'string') ||
    !Array.isArray(rows) ||
    rows.length > 10000 ||
    !rows.every(
      (row) =>
        Array.isArray(row) &&
        row.length === columns.length &&
        row.every(
          (cell) =>
            cell === null ||
            typeof cell === 'string' ||
            typeof cell === 'boolean' ||
            Number.isFinite(cell)
        )
    )
  ) {
    return <p>Could not display this table. Check its columns and row values.</p>;
  }
  return (
    <DataTable key={revision} component={component} columns={columns} rows={rows} {...actions} />
  );
}

function columnLabels(columns: string[]) {
  const counts = new Map<string, number>();
  for (const name of columns) counts.set(name, (counts.get(name) ?? 0) + 1);
  return columns.map((name, index) => {
    if (!name.trim()) return `Column ${index + 1}`;
    return counts.get(name) === 1 ? name : `${name} (column ${index + 1})`;
  });
}

function cellLabel(value: Cell) {
  if (value === null) return '—';
  return value === '' ? '(empty)' : String(value);
}

/** A number as it was given, without the noise of binary arithmetic (93.79, not 93.78999999999999). */
const plain = (value: number) => (Number.isInteger(value) ? value : Number(value.toPrecision(14)));

/**
 * How many decimals a column of numbers is printed with, so that its points line up: those of its
 * most exact number, never fewer, because a table must not round what it was given. -1 prints each
 * number as it is (powers, long fractions), null is a column of something else.
 */
function columnDecimals(rows: Cell[][], column: number) {
  let places: number | null = null;
  for (const row of rows) {
    const value = row[column];
    if (value === null) continue;
    if (typeof value !== 'number') return null;
    const text = String(plain(value));
    const own = text.includes('e') ? Infinity : (text.split('.')[1]?.length ?? 0);
    places = Math.max(places ?? 0, own);
  }
  return places !== null && places > 4 ? -1 : places;
}

const count = (n: number) => n.toLocaleString('en-US');

function DataTable({
  component,
  columns,
  rows,
  ask,
  readOnly,
}: Frame & ActionProps & { component: Component }) {
  const itemMenu = useItemMenu();
  const { figure, look } = useLook(component);
  const [active, setActive] = useState({ row: 0, column: 0 });
  const [filter, setFilter] = useState('');
  const [sort, setSort] = useState<Sort>();
  const [page, setPage] = useState(0);
  // The row numbers and their checkboxes come only when a person asks for them.
  const [selecting, setSelecting] = useState(false);
  const [selected, setSelected] = useState<number[]>([]);
  const [measure, overflow] = useOverflowsSideways<HTMLDivElement>();
  const labels = useMemo(() => columnLabels(columns), [columns]);
  const decimals = useMemo(
    () => columns.map((_, column) => columnDecimals(rows, column)),
    [columns, rows]
  );
  const print = useCallback(
    (cell: Cell, column: number) => {
      if (typeof cell !== 'number') return cellLabel(cell);
      const places = decimals[column];
      const text = places === null || places < 0 ? String(plain(cell)) : cell.toFixed(places);
      return text.replace(/-/g, '−');
    },
    [decimals]
  );
  const long = rows.length >= LONG_TABLE;
  const pageSize = Math.min(PAGE_ROWS[figure.place], Math.floor(512 / columns.length));
  const term = filter.trim().toLocaleLowerCase();
  const matches = useMemo(() => {
    const indexes = rows.map((_, index) => index);
    const holds = (text: string) => text.toLocaleLowerCase().includes(term);
    const filtered = term
      ? indexes.filter((index) =>
          rows[index].some(
            (cell, column) =>
              // A missing value is a dash on the page, and never the word behind it.
              (cell !== null && holds(String(cell))) || holds(print(cell, column))
          )
        )
      : indexes;
    if (sort) {
      const { column, direction } = sort;
      filtered.sort((a, b) => compare(rows[a][column], rows[b][column], direction));
    }
    return filtered;
  }, [term, rows, sort, print]);
  const start = page * pageSize;
  const visible = matches.slice(start, start + pageSize);
  const wraps = columns.map(
    (_, column) =>
      decimals[column] === null &&
      visible.some((index) => cellLabel(rows[index][column]).length > LONG_WORDS)
  );
  const breaks = (column: number) =>
    !column && visible.some((index) => cellLabel(rows[index][0]).length > LONG_NAME);
  const selection = selected.map((i) => ({ row: i + 1, values: rows[i] }));
  const details = { columns: labels, rows: selection };
  const includeValues = selected.length > 0 && fitsDraft(details);
  const rowNumbers = selection.map(({ row }) => row);
  const pages = Math.ceil(matches.length / pageSize);
  useViewDetails({
    Rows: matches.length ? `${start + 1}–${start + visible.length} of ${matches.length}` : '0 rows',
    ...(pages > 1 && { Page: `${page + 1} of ${pages}` }),
    ...(sort && { 'Sorted by': `${labels[sort.column]} (${sort.direction})` }),
    ...filterDetails(filter),
    ...(selected.length > 0 && { 'Selected rows': rowNumbers.join(', ') }),
  });
  const shown =
    pages > 1
      ? `${count(start + 1)}–${count(start + visible.length)} of ${count(matches.length)}`
      : `${term ? count(matches.length) + ' of ' : ''}${count(rows.length)} rows`;

  /** What a look asks of one cell. A color is a tint behind the words, which keep the page's ink. */
  const cellLook = (index: number, column: number) => {
    if (!look.on) return undefined;
    const { ground, ink } = figure.look;
    const { color, opacity, ring, hidden } = look.style('cell', index * columns.length + column, {
      color: ground,
    } as MarkStyle);
    return {
      hidden,
      style: {
        ...(color !== ground && { background: `color-mix(in srgb, ${color} 24%, transparent)` }),
        // The words fade, and the line under the row does not.
        ...(opacity !== undefined && {
          color: `color-mix(in srgb, currentcolor ${opacity * 100}%, transparent)`,
        }),
        ...(ring && { boxShadow: `inset 0 0 0 1.5px ${ink}` }),
      },
    };
  };
  const ownWidth = look.look?.width != null ? look.width(720) : undefined;

  return (
    <div
      className="br-data-tools"
      data-place={figure.place}
      style={look.on && ownWidth ? { maxWidth: ownWidth } : undefined}
    >
      {long && (
        <Input
          type="search"
          className="br-data-tools__filter"
          autoComplete="off"
          onKeyDown={(event) => {
            if (event.key === 'Enter') event.preventDefault();
          }}
          aria-label="Filter rows"
          placeholder="Filter rows"
          value={filter}
          onChange={(e) => {
            setFilter(e.target.value);
            setPage(0);
            setSelected([]);
          }}
        />
      )}
      <div
        ref={measure}
        className="br-data-tools__scroll"
        {...scrollRegionProps(overflow, 'Table rows')}
      >
        <table
          aria-label={typeof component.title === 'string' ? component.title : 'Data table'}
          style={
            {
              '--br-data-page': figure.look.ground,
              ...(look.on && {
                '--br-data-font': figure.font,
                fontSize: `${look.text(15) * figure.scale}px`,
              }),
            } as CSSProperties
          }
        >
          <thead
            onKeyDown={(event) => {
              const buttons = event.currentTarget.querySelectorAll('button');
              const current = Array.from(buttons).indexOf(event.target as HTMLButtonElement);
              const targets = {
                ArrowLeft: current - 1,
                ArrowRight: current + 1,
                Home: 0,
                End: buttons.length - 1,
              };
              const target = targets[event.key as keyof typeof targets];
              if (current >= 0 && buttons[target]) {
                event.preventDefault();
                buttons[target].focus();
              }
            }}
          >
            <tr>
              {selecting && (
                <th scope="col">
                  <span className="sr-only">Row</span>
                </th>
              )}
              {columns.map((_, i) => {
                const current = sort?.column === i ? sort.direction : undefined;
                const Arrow = current === 'descending' ? ArrowDown : ArrowUp;
                return (
                  <th
                    key={i}
                    scope="col"
                    aria-sort={current}
                    data-number={decimals[i] !== null || undefined}
                    data-wraps={wraps[i] || labels[i].length > LONG_WORDS || undefined}
                    data-breaks={labels[i].length > LONG_NAME || undefined}
                    {...inspectOnPress<HTMLTableCellElement>((event) =>
                      itemMenu(event, labels[i], { Column: labels[i] })
                    )}
                  >
                    {/* Up, then down, then the order the rows came in. */}
                    <button
                      type="button"
                      onClick={() => {
                        setSort(
                          current === 'descending'
                            ? undefined
                            : { column: i, direction: current ? 'descending' : 'ascending' }
                        );
                        setPage(0);
                      }}
                    >
                      {labels[i]}
                      <Arrow aria-hidden size={12} />
                    </button>
                  </th>
                );
              })}
              <td aria-hidden="true" />
            </tr>
          </thead>
          <tbody
            onKeyDown={(event) => {
              if (!(event.target instanceof HTMLTableCellElement) || event.target.tagName !== 'TD')
                return;
              const target = event.target;
              const row = (target.parentElement as HTMLTableRowElement).sectionRowIndex;
              const column = target.cellIndex;
              const first = selecting ? 1 : 0;
              const last = first + columns.length - 1;
              const positions: Record<string, [number, number]> = {
                ArrowLeft: [row, Math.max(first, column - 1)],
                ArrowRight: [row, Math.min(last, column + 1)],
                ArrowUp: [Math.max(0, row - 1), column],
                ArrowDown: [Math.min(visible.length - 1, row + 1), column],
                Home: [event.ctrlKey ? 0 : row, first],
                End: [event.ctrlKey ? visible.length - 1 : row, last],
              };
              if (!Object.prototype.hasOwnProperty.call(positions, event.key)) return;
              event.preventDefault();
              const [nextRow, nextColumn] = positions[event.key];
              event.currentTarget.rows[nextRow].cells[nextColumn].focus();
            }}
          >
            {visible.map((index, position) => {
              const checked = selected.includes(index);
              return (
                <tr key={index} data-selected={checked || undefined}>
                  {selecting && (
                    <th
                      scope="row"
                      {...inspectOnPress<HTMLTableCellElement>((event) => {
                        if (event.target instanceof HTMLInputElement) return;
                        const row = index + 1;
                        const record = { columns: labels, rows: [{ row, values: rows[index] }] };
                        if (fitsDraft(record)) {
                          const cells = rows[index].map(
                            (value, i) => `${labels[i]} = ${cellLabel(value)}`
                          );
                          itemMenu(event, `Row ${row}: ${cells.join(', ')}`, record);
                        } else {
                          itemMenu(event, `Row ${row}`, { rowNumbers: [row] });
                        }
                      })}
                    >
                      <label>
                        <Checkbox
                          aria-label={`Select row ${index + 1}`}
                          checked={checked}
                          disabled={!checked && selected.length === MAX_SELECTION}
                          onChange={() =>
                            setSelected(
                              checked ? selected.filter((i) => i !== index) : [...selected, index]
                            )
                          }
                        />
                        {index + 1}
                      </label>
                    </th>
                  )}
                  {rows[index].map((cell, i) => {
                    const asked = cellLook(index, i);
                    return (
                      <td
                        key={i}
                        data-number={
                          decimals[i] !== null || typeof cell === 'number' ? true : undefined
                        }
                        data-wraps={wraps[i] || undefined}
                        data-breaks={breaks(i) || undefined}
                        data-missing={cell === null || cell === '' || undefined}
                        style={asked?.style}
                        tabIndex={
                          position === Math.min(active.row, visible.length - 1) &&
                          i === active.column
                            ? 0
                            : -1
                        }
                        onFocus={() => {
                          if (active.row !== position || active.column !== i)
                            setActive({ row: position, column: i });
                        }}
                        {...inspectOnPress<HTMLTableCellElement>((event) =>
                          itemMenu(event, cellLabel(cell), {
                            Row: index + 1,
                            Column: labels[i],
                            Value: cell,
                          })
                        )}
                      >
                        {asked?.hidden ? null : cell === null ? (
                          <span aria-label="Null">—</span>
                        ) : (
                          print(cell, i)
                        )}
                      </td>
                    );
                  })}
                  {/* Takes the room that is left, so columns are as wide as their words. */}
                  <td aria-hidden="true" />
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {look.notes.length > 0 && <p className="br-data-tools__note">{look.notes.join(' ')}</p>}
      {!rows.length && <p className="br-data-tools__note">No rows supplied.</p>}
      {long && (
        <div className="br-data-tools__foot">
          <span role="status">{matches.length ? shown : 'No rows match this filter.'}</span>
          {pages > 1 && (
            <>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={!page}
                onClick={() => setPage(page - 1)}
              >
                Previous
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={page + 1 >= pages}
                onClick={() => setPage(page + 1)}
              >
                Next
              </Button>
            </>
          )}
          {!readOnly && (
            <div>
              {selecting && (
                <span role="status">
                  {selected.length
                    ? `Selected rows ${rowNumbers.join(', ')}.`
                    : `Select up to ${MAX_SELECTION} rows.`}
                  {selected.length > 0 && !includeValues && ' Only row numbers fit in this draft.'}
                </span>
              )}
              {selected.length > 0 && (
                <Button
                  key="ask"
                  type="button"
                  variant="secondary"
                  size="sm"
                  onClick={() =>
                    ask('What stands out in these rows?', includeValues ? details : { rowNumbers })
                  }
                >
                  Ask about selection
                </Button>
              )}
              {/* One button for both ways, so the keyboard's place is never lost. */}
              <Button
                key="select"
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  setSelected([]);
                  setSelecting(!selecting);
                }}
              >
                {!selecting ? 'Select rows' : selected.length ? 'Clear selection' : 'Cancel'}
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function isField(field: unknown): field is Field {
  if (!field || typeof field !== 'object') return false;
  const { name, label, type, value, options, min, max, required } = field as Field;
  if (
    typeof name !== 'string' ||
    !/^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}$/.test(name) ||
    !safeKey(name) ||
    (type !== 'select' && options !== undefined) ||
    (type !== 'number' && (min !== undefined || max !== undefined)) ||
    typeof label !== 'string' ||
    !label.trim() ||
    (required !== undefined && typeof required !== 'boolean')
  )
    return false;
  switch (type) {
    case 'text':
      return value === undefined || typeof value === 'string';
    case 'boolean':
      return value === undefined || typeof value === 'boolean';
    case 'number':
      return (
        (value === undefined || Number.isFinite(value)) &&
        (min === undefined || Number.isFinite(min)) &&
        (max === undefined || Number.isFinite(max)) &&
        (min === undefined || max === undefined || min <= max)
      );
    case 'select':
      return (
        Array.isArray(options) &&
        options.length > 0 &&
        options.length <= 256 &&
        options.every((option) => typeof option === 'string' && option.trim()) &&
        (value === undefined || (typeof value === 'string' && options.includes(value)))
      );
    default:
      return false;
  }
}

function fieldError(field: Field, raw: string): string | undefined {
  const text = raw.trim();
  if (!text) return field.required ? 'Enter a value.' : undefined;
  if (field.type === 'select' && !field.options?.includes(raw)) return 'Choose a listed option.';
  if (field.type === 'boolean' && raw !== 'true' && raw !== 'false') return 'Choose Yes or No.';
  if (field.type === 'number') {
    const number = Number(text);
    if (!/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(text) || !Number.isFinite(number)) {
      return 'Enter a finite number.';
    }
    if (Number.isInteger(number) && !Number.isSafeInteger(number)) return 'Enter a smaller number.';
    if (number === 0 && /[1-9]/.test(text.split(/[eE]/)[0]))
      return 'This number is too close to zero.';
    if (field.min !== undefined && number < field.min) return `Enter at least ${field.min}.`;
    if (field.max !== undefined && number > field.max) return `Enter at most ${field.max}.`;
  }
  return undefined;
}

export function ParameterForm({ component, ...actions }: ScientificProps) {
  const { fields, submitLabel } = component;
  const revision = useRevision([fields, submitLabel, actions.readOnly]);
  if (
    !Array.isArray(fields) ||
    !fields.length ||
    fields.length > 64 ||
    !fields.every(isField) ||
    new Set(fields.map((field) => field.name)).size !== fields.length
  ) {
    return <p>Could not display these parameters. Check the names, choices and ranges.</p>;
  }
  return (
    <ParameterEditor
      key={revision}
      fields={fields}
      request={typeof submitLabel === 'string' ? submitLabel : undefined}
      {...actions}
    />
  );
}

function ParameterEditor({
  fields,
  request,
  ask,
  readOnly,
}: ActionProps & { fields: Field[]; request?: string }) {
  const id = useId();
  const [values, setValues] = useState(() => fields.map(({ value }) => String(value ?? '')));
  const [review, setReview] = useState(false);
  const labels = fields.map(({ label }) => label.trim().toLowerCase());
  const errors = fields.map((field, i) => fieldError(field, values[i]));
  const parameters = Object.fromEntries(
    fields.flatMap((field, i) => {
      const raw = values[i];
      if (!raw.trim()) return [];
      const value =
        field.type === 'number' ? Number(raw) : field.type === 'boolean' ? raw === 'true' : raw;
      return [[field.name, value]];
    })
  );
  const context = { parameters };
  function draft() {
    const first = errors.findIndex(Boolean);
    setReview(true);
    if (readOnly || first >= 0) {
      if (first >= 0) document.getElementById(`${id}-${first}`)?.focus();
      return;
    }
    if (fitsDraft(context)) ask('How would these parameters affect the result?', context);
  }

  return (
    <div className="br-data-tools" role="group" aria-label="Parameters">
      {request && (
        <p>
          <span className="br-data-tools__hint">Suggested request</span>
          <bdi>{request}</bdi>
        </p>
      )}
      {fields.map((field, i) => {
        const key = `${id}-${i}`;
        const error = review && errors[i];
        const showName =
          labels[i] !== field.name.toLowerCase() ||
          labels.indexOf(labels[i]) !== labels.lastIndexOf(labels[i]);
        const hasRange = field.min !== undefined || field.max !== undefined;
        const options = field.type === 'boolean' ? ['true', 'false'] : field.options;
        const props = {
          id: key,
          value: values[i],
          disabled: readOnly,
          autoComplete: 'off',
          'aria-invalid': !!error,
          'aria-required': !!field.required,
          'aria-describedby':
            [showName && key + '-name', hasRange && key + '-range', error && key + '-error']
              .filter(Boolean)
              .join(' ') || undefined,
          onChange: (
            e: ChangeEvent<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>
          ) => {
            const next = [...values];
            next[i] = e.target.value;
            setValues(next);
          },
        };
        return (
          <div className="br-data-tools__field" key={field.name}>
            <div>
              <label htmlFor={key}>
                <bdi>{field.label}</bdi>
                {field.required && ' *'}
              </label>
              {showName && <code id={key + '-name'}>{field.name}</code>}
              {hasRange && (
                <span className="br-data-tools__hint" id={key + '-range'}>
                  {field.min !== undefined && field.max !== undefined
                    ? `${field.min} to ${field.max}`
                    : field.min !== undefined
                      ? `Minimum ${field.min}`
                      : `Maximum ${field.max}`}
                </span>
              )}
            </div>
            <div>
              {options ? (
                <select className="br-field" {...props}>
                  <option value="">Choose…</option>
                  {options.map((option, index) => (
                    <option key={index} value={option}>
                      {field.type === 'boolean' ? (option === 'true' ? 'Yes' : 'No') : option}
                    </option>
                  ))}
                </select>
              ) : field.type === 'number' ? (
                <Input
                  type="text"
                  inputMode="decimal"
                  maxLength={128}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') event.preventDefault();
                  }}
                  {...props}
                />
              ) : (
                <textarea
                  className="br-field"
                  rows={1}
                  maxLength={4096}
                  spellCheck={false}
                  {...props}
                />
              )}
              {error && (
                <span id={key + '-error'} role="alert">
                  {error}
                </span>
              )}
            </div>
          </div>
        );
      })}
      {!readOnly && (
        <>
          {review && !fitsDraft(context) && (
            <p role="alert">Shorten the values to fit in a draft.</p>
          )}
          <div className="br-data-tools__bar">
            {fields.some((field) => field.required) && <span>* Required</span>}
            <Button type="button" size="sm" onClick={draft}>
              Draft a question
            </Button>
          </div>
        </>
      )}
    </div>
  );
}

/** Coloring is cut off where it would hold up the page. The words are all there either way. */
const COLORED_UP_TO = 40_000;
const CODE_STYLE: CSSProperties = {
  fontFamily: CODE_FONT_FAMILY,
  fontSize: CODE_FONT_SIZE,
  lineHeight: CODE_LINE_HEIGHT,
  whiteSpace: 'pre-wrap',
  overflowWrap: 'anywhere',
};

/**
 * Words kept as they were written, drawn as the chat draws code. They are only ever text: nothing in
 * them is followed, loaded or run. Copying and asking come from the menu every view has.
 */
function CodeView({
  text,
  language = 'text',
  label,
  size,
  children,
}: {
  text: string;
  language?: string;
  label: string;
  /** The size a look asks for: in px, or as a share of the code's own (`1.25em`). */
  size?: CSSProperties['fontSize'];
  children: ReactNode;
}) {
  const place = useContext(FigurePlaceContext);
  const theme = codeThemesByFamily[useThemeFamily()][useResolvedTheme()];
  const words = useMemo(() => {
    const own = String(size ?? '1em');
    const fontSize = own.endsWith('em') ? `calc(${CODE_FONT_SIZE} * ${parseFloat(own)})` : own;
    const style = size ? { ...CODE_STYLE, fontSize } : CODE_STYLE;
    const colored = text.length <= COLORED_UP_TO ? normalizeCodeLanguage(language) : 'text';
    return colored === 'text' ? (
      <code style={style}>{text}</code>
    ) : (
      <SyntaxHighlighter
        style={theme}
        language={colored}
        PreTag="div"
        customStyle={{ margin: 0, padding: 0, background: 'transparent', overflow: 'visible' }}
        codeTagProps={{ style }}
      >
        {text}
      </SyntaxHighlighter>
    );
  }, [text, language, theme, size]);
  return (
    <div className="br-md-code br-data-tools__code" data-place={place}>
      <div className="br-md-code-head">{children}</div>
      <div className="br-md-code-body" role="region" aria-label={label} tabIndex={0}>
        {words}
      </div>
    </div>
  );
}

export function CodePreview({ component }: ScientificProps) {
  const { language, code } = component;
  const style = usePartStyle(component);
  if (typeof language !== 'string' || typeof code !== 'string')
    return <p>Code preview unavailable.</p>;
  return (
    <div className="br-data-tools" style={style}>
      <CodeView text={code} language={language} label="Code" size={style?.fontSize}>
        <bdi className="br-md-code-lang">{language}</bdi>
      </CodeView>
    </div>
  );
}

// Only the trusted artifact host can open actual files. Even a recognized media
// type or file name here is descriptive text supplied by the assistant.
export function ArtifactViewer({ component }: ScientificProps) {
  const { name, mediaType, description, content } = component;
  const style = usePartStyle(component);
  if (typeof name !== 'string') return <p>Artifact preview unavailable.</p>;
  const about = (
    <>
      <bdi>{name}</bdi>
      {typeof mediaType === 'string' && <bdi className="br-md-code-lang">{mediaType}</bdi>}
    </>
  );
  return (
    <div className="br-data-tools" style={style}>
      {typeof description === 'string' && <p className="br-a2ui-text">{description}</p>}
      {typeof content === 'string' && content.length > 0 ? (
        <CodeView text={content} label={'Text of ' + name} size={style?.fontSize}>
          {about}
        </CodeView>
      ) : (
        <p className="br-data-tools__note">{about} No text preview supplied.</p>
      )}
    </div>
  );
}
