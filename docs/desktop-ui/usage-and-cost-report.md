# The usage and cost report

> **What this is.** Where a person reads what Biorouter has used and spent, for any period, by model, provider, chat or day, and how the desktop report, Home's usage card and `biorouter usage` read the same numbers.
> **Status:** Current.
> **Audience:** end users, and developers working on the usage routes or the report's interface

## Where it is

**Settings > Usage and cost**, the section after Chats, outside Advanced. Its **This month** row
says the month's estimated cost, billed tokens and turns, and **Open report** opens the report.
The section also holds the two limits ([Usage limits](../agent-loop/usage-limits.md)). Home's
usage card opens the same report for its own range and, while costs are shown, puts the
range's cost in place of its Streak tile (the streak stays in the footnote). Every link that
names usage or cost leads to this section: the cost card under the composer, the limit notices,
the deep link `usage`, and the settings tools, which find it as `elsewhere.usage_report` under
words such as cost, spend, bill and audit.

## What the report shows

- **A period.** This month, last month, the last 30 days, the last 12 months, all time, or two
  dates the person picks. Periods start at local midnight. All time names the month the record
  starts ("Since November 2025").
- **One headline.** The period's cost, tokens and turns, and its decision requests when there
  were some. The cost reads "at least" when part of the usage has no price, and the Settings row
  and Home's Cost tile write the same thing as "≥ $x".
- **One bar chart.** By day up to two months, by month past that. A bar's readout gives the
  day's cost and tokens; the arrow keys, Home and End walk the bars and Escape lets go.
- **One table**, grouped **By model**, **By provider**, **By chat** or **By day**, costliest
  first (By day newest first). Ten rows show, and Show all opens the rest.
- **One line about unpriced models**, naming each model with usage and no stored price. Its
  tokens count; its cost does not.
- **Export**, which saves the table as CSV through the person's own save dialog, with the same
  columns as `biorouter usage --csv`.

The rows of every grouping add up to the headline, because each grouping is the same records
bucketed another way.

## What counts

Every billed model request: chats that still exist, chats that were deleted (their usage is kept
without the chat), subagents, scheduled runs and decision models. By chat:

- a chat's row includes its subagents, and says how many and what they cost;
- a scheduled run is a row of its own;
- deleted chats share one row, **Deleted chats**, which opens nothing;
- a chat the caller may not list (a private chat seen without the person's proof, or a Crew
  chat) has its spend kept in one row, **Chats not shown**, with no name or id, so the total
  still adds up.

A row of a chat that still exists opens that chat.

While **Show costs** is off (Settings > Chats), the report, the row and Home's card draw no
dollar anywhere: the headline's large figure is the tokens, the chart and the table show tokens,
and Export leaves out the cost columns.

Providers read by the names a person knows: a decision model's provider is Baseten, Ollama or
Llama Server, never its internal key.

## The route

`GET /usage/report?from&to&group` (`routes/usage.rs`) takes the person's user-action proof, as
every usage route does, so a `biorouter serve` browser shows a note pointing to the desktop app
instead. `group` is `day`, `month`, `model`, `provider`, `chat` or `day_model`. The `chat`
grouping (`session_manager/usage_by_chat.rs`) asks `HttpCaller::lists_session` for each chat's
tier and withholds what it refuses. The CLI reads the same store directly: `biorouter usage --by
day|month|model|provider|chat [--csv]`
([command reference](../cli/command-reference.md#usage-options)).

## Where the code is

- `ui/desktop/src/components/usage/report/`: `CostReport.tsx` (the report),
  `CostReportDialog.tsx` (the dialog, which opens a chat through the app's navigation),
  `CostChart.tsx`, `costReportData.ts` (periods, sums, names, CSV) and `copy.ts`.
- `ui/desktop/src/components/settings/usage/UsagePanel.tsx`: the This month row.
- `ui/desktop/src/components/sessions/HomeUsageCard.tsx`: the Cost tile and the link.
- `crates/biorouter/src/session/session_manager.rs` and `session_manager/usage_by_chat.rs`: the
  groupings.

Tests: `cargo test -p biorouter --lib -- usage`, `cargo test -p biorouter-server --lib
routes::usage`, `cargo test -p biorouter-cli --lib commands::usage`, and in `ui/desktop` `npx
vitest run src/components/usage src/components/settings/usage
src/components/sessions/HomeUsageCard.test.tsx`.

## Related documentation

- [Usage limits](../agent-loop/usage-limits.md): the monthly and per-chat limits in the same
  section.
- [Decision models](decision-models.md#decision-models-in-the-usage-and-cost-report): how
  decision models appear in the report.
- [Shared controls](shared-controls.md): the cost card under the composer.
- [Command reference](../cli/command-reference.md): `biorouter usage`.
