import { getUsageSummary } from '../../../api';
import { isBrowserSurface } from '../../../utils/surface';
import { userActionHeaders } from '../../../utils/userAction';
import { readUsageSnapshot, rememberUsageSnapshot, type UsageSnapshot } from './usageSnapshot';

/** What one month-to-date read returns: the summary the Usage and cost section keeps. */
export type UsageRead = Pick<UsageSnapshot, 'summary'>;

/**
 * Read the month to date: the billing summary behind the "This month" row and the limit rows.
 * The report the row opens reads its own periods (`usage/report/CostReport.tsx`). Every completed
 * read is remembered (`usageSnapshot.ts`), so the next mount of the section starts from it,
 * whoever asked for this one.
 */
export async function loadUsage(): Promise<UsageRead> {
  const readAt = new Date();
  const headers = await userActionHeaders();
  const summaryRes = await getUsageSummary<true>({ headers, throwOnError: true });
  const read: UsageRead = { summary: summaryRes.data };
  rememberUsageSnapshot(readAt, read);
  return read;
}

/**
 * Ask for this month's usage while Settings opens, so the first visit to the section in a
 * process has a read waiting and draws the row at rest too (vision V4-R7-3). Read-only and
 * never louder than the section: a failed read is dropped, and the section reads again and says
 * what it always said. Does nothing when this month has already been read, or on a
 * `biorouter serve` browser, whose daemon refuses these reads to everyone (SD-8; the section says
 * so instead).
 */
export function warmUsageSnapshot(): void {
  if (isBrowserSurface() || readUsageSnapshot()) return;
  void loadUsage().catch(() => {});
}
