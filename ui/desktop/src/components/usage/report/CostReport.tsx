import * as React from 'react';
import { getUsageReport, type UsageReportRow } from '../../../api';
import { toastError, toastSuccess } from '../../../toasts';
import { savedFileParts } from '../../../utils/exportConversation';
import { formatUsd } from '../../../utils/formatUsd';
import { isBrowserSurface } from '../../../utils/surface';
import { formatTokensCompact } from '../../../utils/usageStats';
import { userActionHeaders } from '../../../utils/userAction';
import { Download } from '../../icons/app-icons';
import { SettingSelect } from '../../settings/SettingSelect';
import { Button } from '../../ui/button';
import { InfoTip } from '../../ui/info-tip';
import { Input } from '../../ui/input';
import { SegmentedControl } from '../../ui/segmented-control';
import { ShowAll, foldedCount } from '../../ui/show-all';
import { CostChart } from './CostChart';
import { costReportCopy as copy } from './copy';
import {
  REPORT_GROUPINGS,
  REPORT_PERIODS,
  chartBars,
  costIsPartial,
  exportFileName,
  normalizeCustomRange,
  periodWindow,
  reportCsv,
  rowNames,
  rowTokens,
  sortRows,
  sumRows,
  unpricedModels,
  windowLabel,
  type CustomRange,
  type PeriodWindow,
  type ReportGrouping,
  type ReportPeriod,
} from './costReportData';
import './costReport.css';

/**
 * The usage and cost report: what was spent, on what, and when.
 *
 * A period (this month, last month, 30 days, 12 months, all time, or chosen dates), one headline
 * line, one bar chart and one table grouped by model, provider, chat or day. Every figure comes
 * from `GET /usage/report`, which counts deleted chats, subagents and decision models; the
 * headline is the sum of the table's own rows, so the two can never disagree.
 */

/** Rows a table shows before "Show all". */
const FOLDED_ROWS = 10;

type Load =
  | { status: 'loading' }
  | { status: 'ready'; rows: UsageReportRow[] }
  | { status: 'error' };

type ReportGroup = 'day' | 'month' | 'model' | 'provider' | 'chat';

/**
 * `GET /usage/report` for one window and grouping, cached for the life of the report so switching
 * back to a grouping reads nothing.
 */
function useReport(window: PeriodWindow, group: ReportGroup): [Load, () => void] {
  const cache = React.useRef(new Map<string, UsageReportRow[]>());
  const key = `${window.from}:${window.to}:${group}`;
  const [, rerender] = React.useState(0);
  const [failed, setFailed] = React.useState<string | null>(null);
  const [attempt, setAttempt] = React.useState(0);

  React.useEffect(() => {
    if (cache.current.has(key)) return;
    let cancelled = false;
    setFailed(null);
    void (async () => {
      try {
        const response = await getUsageReport<true>({
          headers: await userActionHeaders(),
          query: { from: window.from, to: window.to, group },
          throwOnError: true,
        });
        cache.current.set(key, response.data.rows);
        if (!cancelled) rerender((n) => n + 1);
      } catch (error) {
        console.error('Failed to load the usage report:', error);
        if (!cancelled) setFailed(key);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [key, window.from, window.to, group, attempt]);

  const rows = cache.current.get(key);
  const load: Load = rows
    ? { status: 'ready', rows }
    : failed === key
      ? { status: 'error' }
      : { status: 'loading' };
  return [load, () => setAttempt((n) => n + 1)];
}

function costCell(row: UsageReportRow): { text: string; title?: string; muted?: boolean } {
  const unmeteredDecisions =
    row.turns === 0 && row.decisions != null && row.decisions.cost == null && !row.hasUnpriced;
  if (row.cost == null) {
    if (unmeteredDecisions) return { text: copy.notMetered, muted: true };
    return rowTokens(row) > 0 ? { text: copy.unpricedCell, muted: true } : { text: formatUsd(0) };
  }
  if (costIsPartial(row)) {
    return { text: copy.lowerBoundCell(row.cost), title: copy.lowerBoundTitle(row.cost) };
  }
  return { text: formatUsd(row.cost) };
}

function Headline({
  rows,
  showCosts,
  label,
}: {
  rows: UsageReportRow[];
  showCosts: boolean;
  label: string;
}) {
  const totals = sumRows(rows);
  const tokensTitle = totals.tokens >= 10_000 ? totals.tokens.toLocaleString('en-US') : undefined;
  const tokens = (
    <span title={tokensTitle}>{copy.tokensPart(formatTokensCompact(totals.tokens))}</span>
  );
  // The one large figure is the cost, or the tokens while costs are hidden; the rest reads beside
  // it at body size.
  const rest = [
    ...(showCosts ? [tokens] : []),
    <span key="turns">{copy.turnsPart(totals.turns)}</span>,
    ...(totals.decisionRequests > 0
      ? [<span key="decisions">{copy.decisionsPart(totals.decisionRequests)}</span>]
      : []),
  ];
  return (
    <div className="br-cost-report__headline" data-testid="cost-report-headline">
      <span className="br-cost-report__total" data-testid="cost-report-total">
        {showCosts ? (
          <>
            {totals.costPartial && totals.cost != null ? (
              <span className="br-cost-report__qualifier">{copy.lowerBound} </span>
            ) : null}
            {totals.cost == null ? copy.unpricedCell : formatUsd(totals.cost)}
          </>
        ) : (
          tokens
        )}
      </span>
      <span className="br-cost-report__facts">
        {rest.map((part, index) => (
          <React.Fragment key={index}>
            {index > 0 ? <span aria-hidden="true"> · </span> : null}
            {part}
          </React.Fragment>
        ))}
      </span>
      <span className="br-cost-report__window">
        {label}
        <InfoTip label={copy.aboutLabel} help={showCosts ? copy.aboutHelp : copy.aboutHelpNoCost} />
      </span>
    </div>
  );
}

function ReportTable({
  rows,
  grouping,
  showCosts,
  onOpenChat,
}: {
  rows: UsageReportRow[];
  grouping: ReportGrouping;
  showCosts: boolean;
  onOpenChat?: (sessionId: string) => void;
}) {
  const [expanded, setExpanded] = React.useState(false);
  const listId = React.useId();
  const sorted = sortRows(rows, grouping, showCosts);
  const shown = expanded ? sorted : sorted.slice(0, foldedCount(sorted.length, FOLDED_ROWS));
  // Named across every row, so a pair that reads alike is told apart even when one is folded.
  const names = rowNames(sorted, grouping, showCosts);
  return (
    <>
      <table
        className="br-cost-report__table"
        id={listId}
        data-testid="cost-report-table"
        data-grouping={grouping}
      >
        <thead>
          <tr>
            <th scope="col">{copy.columns.name(grouping)}</th>
            <th scope="col" className="br-cost-report__num">
              {copy.columns.tokens}
            </th>
            <th scope="col" className="br-cost-report__num">
              {copy.columns.turns}
            </th>
            {showCosts ? (
              <th scope="col" className="br-cost-report__num">
                {copy.columns.cost}
              </th>
            ) : null}
          </tr>
        </thead>
        <tbody>
          {shown.map((row, index) => {
            const name = names[index];
            const cost = costCell(row);
            const tokens = rowTokens(row);
            const decisionsOnly = row.turns === 0 && (row.decisionRequests ?? 0) > 0;
            return (
              <tr
                key={`${row.date ?? ''}:${row.provider ?? ''}:${row.modelId ?? ''}:${row.chat?.sessionId ?? row.chat?.kind ?? ''}:${index}`}
                data-testid="cost-report-row"
              >
                <th
                  scope="row"
                  className="br-cost-report__name"
                  data-muted={name.muted || undefined}
                >
                  {name.sessionId && onOpenChat ? (
                    <button
                      type="button"
                      className="br-cost-report__link"
                      onClick={() => onOpenChat(name.sessionId!)}
                      aria-label={copy.openChat(name.name)}
                    >
                      {name.name}
                    </button>
                  ) : (
                    <span className="br-cost-report__label">{name.name}</span>
                  )}
                  {name.detail ? (
                    <span className="br-cost-report__detail">{name.detail}</span>
                  ) : null}
                </th>
                <td
                  className="br-cost-report__num"
                  title={tokens >= 10_000 ? tokens.toLocaleString('en-US') : undefined}
                >
                  {formatTokensCompact(tokens)}
                </td>
                <td className="br-cost-report__num" data-muted={decisionsOnly || undefined}>
                  {decisionsOnly ? (
                    <span className="sr-only">{copy.notTurns}</span>
                  ) : (
                    row.turns.toLocaleString('en-US')
                  )}
                </td>
                {showCosts ? (
                  <td
                    className="br-cost-report__num"
                    title={cost.title}
                    data-muted={cost.muted || undefined}
                  >
                    {cost.text}
                  </td>
                ) : null}
              </tr>
            );
          })}
        </tbody>
      </table>
      {foldedCount(sorted.length, FOLDED_ROWS) < sorted.length ? (
        <div className="br-cost-report__more">
          <ShowAll
            total={sorted.length}
            expanded={expanded}
            onExpandedChange={setExpanded}
            noun={copy.rowsNoun(grouping)}
            controls={listId}
            testId="cost-report-show-all"
          />
        </div>
      ) : null}
    </>
  );
}

async function saveCsv(csv: string, fileName: string) {
  const electron = window.electron;
  if (isBrowserSurface() || !electron?.showSaveDialog || !electron?.writeFile) {
    const blob = new Blob([csv], { type: 'text/csv' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = fileName;
    document.body.appendChild(anchor);
    anchor.click();
    document.body.removeChild(anchor);
    URL.revokeObjectURL(url);
    return;
  }
  const choice = await electron.showSaveDialog({
    title: copy.exportTitle,
    defaultPath: fileName,
    filters: [{ name: 'CSV', extensions: ['csv'] }],
  });
  if (choice.canceled || !choice.filePath) return;
  let written = false;
  try {
    written = await electron.writeFile(choice.filePath, csv);
  } catch (error) {
    console.error('Failed to save the usage export:', error);
  }
  if (!written) {
    toastError({ title: copy.exportFailed, msg: savedFileParts(choice.filePath).folder });
    return;
  }
  const { file, folder } = savedFileParts(choice.filePath);
  toastSuccess({ title: copy.exported(file), msg: folder });
}

export interface CostReportProps {
  showCosts: boolean;
  initialPeriod?: ReportPeriod;
  initialCustom?: CustomRange | null;
  onOpenChat?: (sessionId: string) => void;
  /** The clock, for tests. */
  now?: Date;
}

export function CostReport({
  showCosts,
  initialPeriod = 'this_month',
  initialCustom = null,
  onOpenChat,
  now: fixedNow,
}: CostReportProps) {
  // One clock for the life of the report, so a window's key does not move between renders.
  const [now] = React.useState(() => fixedNow ?? new Date());
  const [period, setPeriod] = React.useState<ReportPeriod>(initialPeriod);
  const [custom, setCustom] = React.useState<CustomRange>(() =>
    normalizeCustomRange(initialCustom, now)
  );
  const [grouping, setGrouping] = React.useState<ReportGrouping>('model');

  const window = React.useMemo(() => periodWindow(period, now, custom), [period, now, custom]);

  const [chartLoad, retryChart] = useReport(window, window.bucket);
  const [modelLoad, retryModels] = useReport(window, 'model');
  const [tableLoad, retryTable] = useReport(window, grouping);

  const failed =
    chartLoad.status === 'error' || modelLoad.status === 'error' || tableLoad.status === 'error';
  const retry = () => {
    retryChart();
    retryModels();
    retryTable();
  };

  // The day table lists active days only; the chart is the calendar.
  const active = (row: UsageReportRow) => rowTokens(row) > 0 || row.turns > 0;
  const tableRows =
    tableLoad.status === 'ready'
      ? tableLoad.rows.filter((row) => grouping !== 'day' || active(row))
      : [];
  // The headline is the sum of the table's rows. While another grouping loads it is the sum of
  // the chart's, which the daemon prices from the same records, so the figure does not move.
  const headlineRows =
    tableLoad.status === 'ready'
      ? tableRows
      : chartLoad.status === 'ready'
        ? chartLoad.rows.filter(active)
        : null;
  const unpriced = showCosts && modelLoad.status === 'ready' ? unpricedModels(modelLoad.rows) : [];
  const empty = headlineRows != null && headlineRows.length === 0;

  const periodOptions = REPORT_PERIODS.map((value) => ({
    value,
    label: copy.periods[value],
    testId: `cost-report-period-${value}`,
  }));
  const groupingOptions = REPORT_GROUPINGS.map((value) => ({
    value,
    label: copy.groupings[value],
    testId: `cost-report-group-${value}`,
  }));

  const onExport = () => {
    if (tableLoad.status !== 'ready') return;
    const rows = sortRows(tableRows, grouping, showCosts);
    void saveCsv(reportCsv(rows, grouping, showCosts), exportFileName(window, grouping));
  };

  return (
    <div className="br-cost-report" data-testid="cost-report" data-period={period}>
      <div className="br-cost-report__controls">
        <div className="br-cost-report__period">
          <SettingSelect
            aria-label={copy.periodLabel}
            options={periodOptions}
            value={period}
            onValueChange={setPeriod}
            triggerClassName="br-cost-report__period-trigger"
            contentClassName="w-48"
            data-testid="cost-report-period"
          />
          {period === 'custom' ? (
            <div className="br-cost-report__dates">
              <label className="br-cost-report__date">
                <span>{copy.customFrom}</span>
                <Input
                  type="date"
                  value={custom.from}
                  max={custom.to}
                  onChange={(event) =>
                    setCustom(normalizeCustomRange({ ...custom, from: event.target.value }, now))
                  }
                  data-testid="cost-report-from"
                />
              </label>
              <label className="br-cost-report__date">
                <span>{copy.customTo}</span>
                <Input
                  type="date"
                  value={custom.to}
                  min={custom.from}
                  onChange={(event) =>
                    setCustom(normalizeCustomRange({ ...custom, to: event.target.value }, now))
                  }
                  data-testid="cost-report-to"
                />
              </label>
            </div>
          ) : null}
        </div>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={onExport}
          disabled={tableLoad.status !== 'ready' || empty}
          aria-label={copy.exportName}
          data-testid="cost-report-export"
        >
          <Download aria-hidden="true" />
          {copy.export}
        </Button>
      </div>

      {failed ? (
        <div className="br-cost-report__state" role="alert" data-testid="cost-report-error">
          <span>{copy.loadError}</span>
          <Button type="button" variant="secondary" size="sm" onClick={retry}>
            {copy.retry}
          </Button>
        </div>
      ) : headlineRows == null ? (
        <div className="br-cost-report__state" aria-busy="true" data-testid="cost-report-loading">
          <span className="sr-only">{copy.loading}</span>
        </div>
      ) : (
        <>
          <Headline
            rows={headlineRows}
            showCosts={showCosts}
            label={windowLabel(window, period, chartLoad.status === 'ready' ? chartLoad.rows : [])}
          />
          {unpriced.length > 0 ? (
            <p className="br-cost-report__unpriced" data-testid="cost-report-unpriced">
              {copy.unpriced(unpriced)}
            </p>
          ) : null}

          {empty ? (
            <p className="br-cost-report__empty" data-testid="cost-report-empty">
              {copy.empty}
            </p>
          ) : (
            <>
              {chartLoad.status === 'ready' ? (
                <CostChart
                  bars={chartBars(window, chartLoad.rows, showCosts)}
                  bucket={window.bucket}
                  costs={showCosts}
                />
              ) : (
                <div className="br-cost-chart br-cost-chart--pending" aria-busy="true" />
              )}

              <div className="br-cost-report__group">
                <SegmentedControl
                  aria-label={copy.groupingLabel}
                  options={groupingOptions}
                  value={grouping}
                  onValueChange={setGrouping}
                  data-testid="cost-report-grouping"
                />
              </div>
              {tableLoad.status === 'ready' ? (
                <ReportTable
                  key={`${grouping}:${window.from}:${window.to}`}
                  rows={tableRows}
                  grouping={grouping}
                  showCosts={showCosts}
                  onOpenChat={onOpenChat}
                />
              ) : (
                <div
                  className="br-cost-report__table-pending"
                  aria-busy="true"
                  data-testid="cost-report-table-loading"
                >
                  <span className="sr-only">{copy.loading}</span>
                </div>
              )}
            </>
          )}
        </>
      )}
    </div>
  );
}
