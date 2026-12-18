import { useState } from 'react';
import type { UsageReportRow, UsageSummaryResponse, UsageTotals } from '../../../api';
import { formatUsd } from '../../../utils/formatUsd';
import { billedTokens, knownBilledTokens } from '../../../utils/usageAccounting';
import { formatTokensCompact } from '../../../utils/usageStats';
import { Button } from '../../ui/button';
import { SettingRow } from '../../ui/setting-row';
import { settingsUsageCopy as copy } from '../../usage/copy';
import { CostReportDialog } from '../../usage/report/CostReportDialog';
import { costReportCopy } from '../../usage/report/copy';
import '../../usage/usage.css';

/**
 * Settings > Usage and cost (spec 3.9): the BILLING view, which counts deleted chats, subagent
 * turns and decision models (issue #224), unlike Home's activity card. One row ("This month", its
 * cost, tokens and turns, Open report); the report itself is `usage/report/CostReport.tsx`, which
 * answers any period by model, provider, chat or day. The formatters below are shared with the
 * limit rows and their tests.
 */

export interface UsagePanelProps {
  summary: UsageSummaryResponse;
  /**
   * Whether dollar figures are drawn (Settings > App > Show costs). Off drops every cost and
   * keeps tokens and turns, so the row and the report stay where they are instead of the whole
   * section unmounting and moving every row below it (vision V4-02). Default on.
   */
  showCosts?: boolean;
}

export function formatTokens(n: number | null | undefined): string {
  return typeof n === 'number' && Number.isFinite(n) && n >= 0
    ? n.toLocaleString('en-US')
    : 'Not recorded';
}

export function formatCost(cost: number | null | undefined): string {
  if (cost === null || cost === undefined || !Number.isFinite(cost) || cost < 0) {
    return 'Unavailable';
  }
  // The shared dollar format, so a month's cost reads as the composer and the limit notices do.
  return formatUsd(cost);
}

export function formatCostEstimate(cost: number | null | undefined): string {
  return formatCost(cost);
}

export function formatBilledTokens(row: UsageReportRow | UsageTotals): string {
  const exact = billedTokens(row);
  if (exact !== null) return formatTokens(exact);
  const knownSubtotal = knownBilledTokens(row);
  return knownSubtotal > 0 ? formatTokens(knownSubtotal) : 'Unavailable';
}

/** The app's one compact token format (`usageStats.formatTokensCompact`), with "Not recorded". */
export function formatCompactTokens(n: number | null | undefined): string {
  if (typeof n !== 'number' || !Number.isFinite(n) || n < 0) return 'Not recorded';
  return formatTokensCompact(n);
}

function billedTokenValue(row: UsageReportRow | UsageTotals): number | null {
  const exact = billedTokens(row);
  if (exact !== null) return exact;
  const knownSubtotal = knownBilledTokens(row);
  return knownSubtotal > 0 ? knownSubtotal : null;
}

export function UsagePanel({ summary, showCosts = true }: UsagePanelProps) {
  const [reportOpen, setReportOpen] = useState(false);
  const month = summary.monthToDate;
  const monthTokens = billedTokenValue(month);

  return (
    <div data-testid="usage-panel">
      <SettingRow
        data-setting-id="elsewhere.usage_report"
        label={copy.rowLabel}
        help={showCosts ? copy.rowHelp(summary.month) : copy.rowHelpNoCost(summary.month)}
        value={
          <span>
            {showCosts && (
              <>
                {/* "≥" as the report's headline says "at least": part of the month has no price. */}
                {month.hasUnpriced && month.cost != null ? (
                  <span title={costReportCopy.lowerBoundTitle(month.cost)}>
                    {costReportCopy.lowerBoundCell(month.cost)}
                  </span>
                ) : (
                  <span>{formatCostEstimate(month.cost)}</span>
                )}
                {' · '}
              </>
            )}
            <span title={formatBilledTokens(month)}>
              {monthTokens === null ? formatBilledTokens(month) : formatCompactTokens(monthTokens)}
            </span>{' '}
            tokens
            {' · '}
            <span>{month.turns.toLocaleString('en-US')}</span>{' '}
            {month.turns === 1 ? 'turn' : 'turns'}
          </span>
        }
      >
        <Button
          type="button"
          size="sm"
          variant="secondary"
          onClick={() => setReportOpen(true)}
          aria-label={copy.detailsName}
          data-testid="usage-open-report"
        >
          {copy.details}
        </Button>
      </SettingRow>

      <CostReportDialog open={reportOpen} onOpenChange={setReportOpen} showCosts={showCosts} />
    </div>
  );
}
