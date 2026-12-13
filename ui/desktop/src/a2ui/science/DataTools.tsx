import { useId, useMemo, useState, type ChangeEvent } from 'react';
import { Button } from '../../components/ui/button';
import { Checkbox } from '../../components/ui/Checkbox';
import { Input } from '../../components/ui/input';
import {
  compareTableCells as compare,
  type TableCell as Cell,
  type SortDirection,
} from '../../utils/tableSort';
import { safeKey } from '../data';
import type { ScientificProps } from '../protocol';
import { filterDetails, inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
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
  return <DataTable key={revision} columns={columns} rows={rows} {...actions} />;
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

function DataTable({ columns, rows, ask, readOnly }: Frame & ActionProps) {
  const itemMenu = useItemMenu();
  const [active, setActive] = useState({ row: 0, column: 0 });
  const [filter, setFilter] = useState('');
  const [sort, setSort] = useState<Sort>();
  const [page, setPage] = useState(0);
  const [selected, setSelected] = useState<number[]>([]);
  const labels = useMemo(() => columnLabels(columns), [columns]);
  const pageSize = Math.min(10, Math.floor(512 / columns.length));
  const matches = useMemo(() => {
    const term = filter.trim().toLocaleLowerCase();
    const indexes = rows.map((_, index) => index);
    const filtered = term
      ? indexes.filter((index) =>
          rows[index].some((cell) => String(cell).toLocaleLowerCase().includes(term))
        )
      : indexes;
    if (sort) {
      const { column, direction } = sort;
      filtered.sort((a, b) => compare(rows[a][column], rows[b][column], direction));
    }
    return filtered;
  }, [filter, rows, sort]);
  const start = page * pageSize;
  const visible = matches.slice(start, start + pageSize);
  const selection = selected.map((i) => ({ row: i + 1, values: rows[i] }));
  const details = { columns: labels, rows: selection };
  const includeValues = selected.length > 0 && fitsDraft(details);
  const rowNumbers = selection.map(({ row }) => row);
  const range = matches.length
    ? `${start + 1}–${start + visible.length} of ${matches.length}`
    : '0 rows';
  const pages = Math.ceil(matches.length / pageSize);
  useViewDetails({
    Rows: range,
    ...(pages > 1 && { Page: `${page + 1} of ${pages}` }),
    ...(sort && { 'Sorted by': `${labels[sort.column]} (${sort.direction})` }),
    ...filterDetails(filter),
    ...(selected.length > 0 && { 'Selected rows': rowNumbers.join(', ') }),
  });

  return (
    <div className="br-data-tools">
      <div className="br-data-tools__bar">
        <Input
          type="search"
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
        <span role="status">{range}</span>
        {sort && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => {
              setSort(undefined);
              setPage(0);
            }}
          >
            Clear sort
          </Button>
        )}
      </div>
      <div className="br-data-tools__scroll" tabIndex={0} role="region" aria-label="Table rows">
        <table aria-label="Data table">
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
              <th scope="col">Row</th>
              {columns.map((_, i) => {
                const current = sort?.column === i ? sort.direction : undefined;
                return (
                  <th
                    key={i}
                    scope="col"
                    aria-sort={current}
                    {...inspectOnPress<HTMLTableCellElement>((event) =>
                      itemMenu(event, labels[i], { Column: labels[i] })
                    )}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        setSort({
                          column: i,
                          direction: current === 'ascending' ? 'descending' : 'ascending',
                        });
                        setPage(0);
                      }}
                    >
                      {labels[i]}
                      <span aria-hidden="true">
                        {current === 'ascending' ? ' ↑' : current ? ' ↓' : ' ↕'}
                      </span>
                    </button>
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody
            onKeyDown={(event) => {
              if (!(event.target instanceof HTMLTableCellElement) || event.target.tagName !== 'TD')
                return;
              const target = event.target;
              const row = (target.parentElement as HTMLTableRowElement).sectionRowIndex;
              const column = target.cellIndex;
              const positions: Record<string, [number, number]> = {
                ArrowLeft: [row, Math.max(1, column - 1)],
                ArrowRight: [row, Math.min(columns.length, column + 1)],
                ArrowUp: [Math.max(0, row - 1), column],
                ArrowDown: [Math.min(visible.length - 1, row + 1), column],
                Home: [event.ctrlKey ? 0 : row, 1],
                End: [event.ctrlKey ? visible.length - 1 : row, columns.length],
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
                <tr key={index} data-selected={checked}>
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
                      {!readOnly && (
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
                      )}
                      {index + 1}
                    </label>
                  </th>
                  {rows[index].map((cell, i) => (
                    <td
                      key={i}
                      data-number={typeof cell === 'number'}
                      tabIndex={
                        position === Math.min(active.row, visible.length - 1) && i === active.column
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
                      {cell === null ? <span aria-label="Null">—</span> : cellLabel(cell)}
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {!matches.length && <p>{rows.length ? 'No rows match this filter.' : 'No rows supplied.'}</p>}
      {matches.length > pageSize && (
        <div className="br-data-tools__bar">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={!page}
            onClick={() => setPage(page - 1)}
          >
            Previous
          </Button>
          <span>
            Page {page + 1} of {pages}
          </span>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={start + pageSize >= matches.length}
            onClick={() => setPage(page + 1)}
          >
            Next
          </Button>
        </div>
      )}
      {!readOnly && selected.length > 0 && (
        <>
          <div role="status">
            Selected rows {rowNumbers.join(', ')}.{' '}
            {!includeValues && 'Only row numbers fit in this draft. '}
            {selected.length === MAX_SELECTION && 'Selection limit reached. '}
            Changing the filter clears the selection.
          </div>
          <div className="br-data-tools__bar">
            <Button type="button" variant="secondary" size="sm" onClick={() => setSelected([])}>
              Clear selection
            </Button>
            <Button
              type="button"
              size="sm"
              onClick={() =>
                ask('What stands out in these rows?', includeValues ? details : { rowNumbers })
              }
            >
              Ask about selection
            </Button>
          </div>
        </>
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

function TextPreview({ text, ask, readOnly }: ActionProps & { text: string }) {
  const [wrap, setWrap] = useState(false);
  const [selection, setSelection] = useState('');
  const context = { excerpt: selection };
  const itemMenu = useItemMenu();
  useViewDetails({ 'Wrap lines': wrap ? 'On' : 'Off' });
  return (
    <>
      <textarea
        aria-label="Plain text preview"
        className="br-data-tools__preview"
        readOnly
        spellCheck={false}
        wrap={wrap ? 'soft' : 'off'}
        rows={Math.min(12, text.split('\n', 12).length + 1)}
        value={text}
        {...inspectOnPress<HTMLTextAreaElement>((event) => {
          const { value, selectionStart, selectionEnd } = event.currentTarget;
          const excerpt = value.slice(selectionStart, selectionEnd);
          if (excerpt.trim()) itemMenu(event, excerpt, { excerpt });
        })}
        onSelect={({ currentTarget }) => {
          const { value, selectionStart, selectionEnd } = currentTarget;
          setSelection(value.slice(selectionStart, selectionEnd));
        }}
      />
      <div className="br-data-tools__bar">
        <label>
          <Checkbox checked={wrap} onChange={() => setWrap(!wrap)} />
          Wrap lines
        </label>
        {!readOnly &&
          selection.trim() &&
          (fitsDraft(context) ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => ask('Can you explain this excerpt?', context)}
            >
              Ask about selection
            </Button>
          ) : (
            <span role="status">Select a shorter excerpt to draft a question.</span>
          ))}
      </div>
    </>
  );
}

export function CodePreview({ component: { language, code }, ...actions }: ScientificProps) {
  const revision = useRevision([language, code, actions.readOnly]);
  if (typeof language !== 'string' || typeof code !== 'string')
    return <p>Code preview unavailable.</p>;
  return (
    <div className="br-data-tools">
      <span>
        <bdi>{language}</bdi> · Read only
      </span>
      <TextPreview key={revision} text={code} {...actions} />
    </div>
  );
}

// Only the trusted artifact host can open actual files. Even a recognized media
// type or file name here is descriptive text supplied by the assistant.
export function ArtifactViewer({
  component: { name, mediaType, description, content },
  ...actions
}: ScientificProps) {
  const revision = useRevision([name, mediaType, description, content, actions.readOnly]);
  if (typeof name !== 'string') return <p>Artifact preview unavailable.</p>;
  return (
    <div className="br-data-tools">
      <div>
        <bdi>{name}</bdi>
        {typeof mediaType === 'string' && (
          <>
            {' '}
            · <bdi>{mediaType}</bdi>
          </>
        )}
      </div>
      {typeof description === 'string' && <p>{description}</p>}
      {typeof content === 'string' && content.length > 0 ? (
        <TextPreview key={revision} text={content} {...actions} />
      ) : (
        <p>No text preview supplied.</p>
      )}
    </div>
  );
}
