# Asynchronous operation outcomes

> **What this is.** The `io.biorouter/operation` envelope a job tool attaches to a status result, and how Biorouter reads it: a failed job is not a failed tool call.
> **Status:** Current. Code: `crates/biorouter/src/agents/operation_outcome.rs`, with the readers named under Consumers.
> **Audience:** extension authors whose tools start jobs, and anyone changing how tool results are classified.

A status lookup can succeed while the operation it describes has failed. BioRouter keeps these facts separate: `isError` describes the tool call; the operation envelope describes the asynchronous job. A successful lookup of a failed job keeps `isError: false`.

## Job starts

Long-running shell commands, background tool calls and transfers return a start record with `job_id`, `kind` (`shell`, `tool` or `transfer`) and an optional `log_path` in `structuredContent`. They also carry `_meta["io.biorouter/job"]` with `version: 1`, `id` and `check`. A dispatched check names the producer's own unqualified status `tool` and its `arguments`. The built-in tool and transfer readers are identified by `check.local`.

The start record identifies the job. Its status result can carry `io.biorouter/operation`; for `shell_status` that envelope lives in `_meta`, and scripts still receive the status text. See [Waiting on jobs](waiting-on-jobs.md).

## Producer contract

Return this envelope in the MCP `CallToolResult._meta` object, under the exact key `io.biorouter/operation`:

```json
{
  "version": 1,
  "id": "synthetic-job",
  "status": "failed",
  "error": {
    "code": "query_failed",
    "kind": "tool_failure",
    "message": "Synthetic query could not complete",
    "phase": "execution",
    "retryable": false
  }
}
```

`version`, a nonempty string `id`, and `status` are required. Status is exactly one of `queued`, `running`, `completed`, `failed`, or `cancelled`. Map a timed-out or interrupted job to `failed`; preserve the specific reason in its stable error code and phase. A later failure reading the results of a completed job is a tool-call failure; it does not change that job's completed state.

`error` is optional. When present, its nonempty string `code`, `kind` and `message`, and boolean `retryable`, are required. `phase` is optional and must be a nonempty string when supplied. Use the existing error kinds `not_found`, `permission_denied`, `timeout`, `invalid_args`, `transient`, `tool_failure`, or `internal`. An unknown kind degrades to `tool_failure` without guessing from the message. The explicit retryable flag is preserved. Messages are displayed to the person and must be suitable for that audience. BioRouter applies its credential redaction to this metadata before it reaches the UI or a script's telemetry.

The payload is deliberately strict: malformed fields, unknown status/version, and extra envelope/error fields are ignored rather than interpreted as a failure. Adding new fields requires a new contract version. Servers without the envelope keep their previous behavior. Ordinary content, structured result JSON, and prose containing `status: failed` are never scanned for operation semantics.

## Consumers

The transcript preserves the envelope across save and reload. The tool card shows **Operation failed** separately from **Status lookup completed successfully**, and keeps the status payload available. Queued, running, completed and cancelled operations are not failures.

The failure census reports failed tool calls and failed operations separately. It counts a failed operation once per extension and operation id, even if several status or wait tools report it repeatedly. The loop monitor can use the typed failure as no-progress evidence without changing the lookup's protocol result or reclassifying its error text.

Code Execution records an operation envelope on the corresponding `biorouter/tool-calls` telemetry record. A script can inspect a successful lookup that reports a failed provider job as an ordinary returned value. A failed lookup still throws. BioRouter does not invent an exception or mark the outer script failed merely because it observed a failed operation. The census and nested UI still show the operation failure and its original extension. Only a result from the built-in `code_execution__execute_code`, `code_execution__wait_for` or `code_execution__watch_job` dispatch (or their resolved bare names) can supply this nested telemetry (completed checks during `wait_for` and the initial in-turn check for a process-local `watch_job` can supply these records); another extension cannot attribute a failure to a different extension. For a failed operation the loop guard tracks the outer dispatch identity, so repeated wrappers cannot bypass its stop. An ordinary tool error that a script caught is different: the script handled it, so it counts for the inner tool. The guard warns about that tool and, at the count that stops any failing tool, refuses it inside later scripts. The scripts themselves are not blocked. A call that Biorouter refused, or that did not get the approval it needed, carries `refused` on its record (`guard`, `approval` or `repeated`), because the tool never ran. The guard's warning and its stop follow that value: they say that Biorouter refused the calls, that the calls did not get the approval they needed, or that the tool failed. The outer result does not claim to be that operation when a script has transformed or handled the value.

## Paged exports for extension authors and users

For a large export, an extension can provide a read-only page tool whose MCP result has `structuredContent` in the `rows.v1` shape below. Mark the tool read-only in its annotations and advertise a `cursor` property with JSON Schema type `string` in its input schema. The first call omits `cursor`; subsequent calls supply the previous `next_cursor`. Other arguments must stay fixed. Calls are subject to the current permissions and supplier checks.

```json
{
  "format": "rows.v1",
  "columns": ["item", "count"],
  "rows": [["invented sample", "3"]],
  "snapshot": "sample-snapshot-1",
  "next_cursor": null,
  "completed": true
}
```

All six fields are required, with no extra fields: `format` is the string `rows.v1`; `columns` is an ordered array of unique, nonempty strings; `rows` is an array of arrays of strings, each matching the column count; `snapshot` is a nonempty string that stays the same across pages; `next_cursor` is a string or null; and `completed` is a boolean. An unfinished page has `completed: false` and a nonempty, advancing cursor; a completed page has `completed: true` and a null cursor. The declared columns must match every page. The host rejects repeated cursors, inconsistent snapshots, invalid pages and transfers exceeding its limits.

Transfers run in chats of the app and its server. They are not offered over [ACP](../integrations/acp.md). Start with `code_execution__start_transfer`, supplying `idempotency_key` (string), `tool` (qualified `extension__tool` name), `arguments` (object without `cursor`), `columns` (string array), `expected_rows` (nonnegative integer), `destination` (new workspace CSV filename), and `deadline_seconds` (integer from 1 to 3600). The start returns an operation ID. Use `code_execution__transfer_status` with `{"operation_id":"..."}` to read progress and the final receipt; use `code_execution__cancel_transfer` with that same selector to request cancellation. A transfer already published keeps its receipt.

For a long transfer, register the top-level `code_execution__watch_job` with `code_execution__transfer_status` and the operation ID, then end the turn. An eligible watch can be restored after a daemon restart, subject to revalidation of the chat, supplier and permissions. The terminal notice reports the observed outcome and can trigger a best-effort continuation. Cancelling or expiring the watch stops observation, not the job. A watch deadline is separate from the transfer's job deadline: an expired watch does not prove the job timed out or failed.

After interruption or a **retryable** failure, explicitly repeat the identical start request with the same idempotency key in the same chat and incarnation; it identifies the same operation and can resume its saved progress. Do not automatically retry. Changed requests, lost authorization or invalid saved state can be refused. On Windows, supported recovery uses a local NTFS workspace and staging on that volume; it covers daemon restart while Windows remains running, not a guarantee after power loss.

Before publication the host checks the page schema, snapshot, cursor progress, budgets and exact expected row count, and verifies the approved workspace and staged data. It publishes the completed CSV and returns a receipt with operation ID, path, row count, SHA-256 and source tool. Check the receipt and file when the result matters. Page values and continuation cursors are handled by the transfer rather than put into the chat; the receipt is a compact summary, not the exported rows. Avoid placing sensitive values in the start arguments or chat yourself.

## Reviewing a local HTML preview

For the current local HTML preview, `workspace_read_panel` with `rendered: true` records guest-reported text and layout for the exact file revision. That page-controlled content is untrusted. Separately, `capture: true` captures a PNG for review at the exact revision; a capture receipt establishes that capture occurred, not that the display is correct or that input lineage was independently verified. Review the image separately and repeat the observation or capture if the file revision changes.

## Related documentation

- [Waiting on jobs](waiting-on-jobs.md)
- [Code Execution](../extensions/built-in/code-execution.md)
