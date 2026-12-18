import {
  useCallback,
  useContext,
  useMemo,
  useState,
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
import { FigurePlaceContext } from '../figurePlace';
import type { Component, ScientificProps } from '../protocol';
import { filterDetails, inspectOnPress, useItemMenu, useViewDetails } from '../viewInteraction';
import { useLook, usePartStyle, type MarkStyle } from './useLook';
import './DataTools.css';

type Sort = { column: number; direction: SortDirection };
type Frame = { columns: string[]; rows: Cell[][] };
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
