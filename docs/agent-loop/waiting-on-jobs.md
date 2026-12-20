# Waiting on jobs

> **What this is.** How the agent waits for a long-running job (a database export, a cluster run, a background shell command) without spending a model request on every status check: the `code_execution__wait_for` tool, the `code_execution__watch_job` tool that observes a job outside the turn, the `wait_for()` and `sleep()` functions inside `execute_code` scripts, and the pacing that holds a status check made too soon after the last one.
> **Status:** Current. Code: `crates/biorouter/src/agents/code_execution_extension.rs` and its `wait.rs` and `watch.rs`, `crates/biorouter/src/tool_monitor/job_status.rs` and `poll_pacing.rs`, the one call in `ExtensionManager::dispatch_tool_call`, and the `job_watch` kind in `crates/biorouter-mcp/src/active_work.rs`.
> **Audience:** people who run long jobs from a chat, extension authors whose tools start jobs, and anyone changing the agent loop's tool dispatch.

## Why waiting costs so much

Every model request sends the whole conversation again. Late in a long chat that is hundreds of thousands of input tokens per request. A model that checks a job by ending its turn, reading one status line and asking again pays that price for every check. In one measured session, 118 of 575 requests were such checks (a script that slept, made one status call and returned to the model), about a quarter of all input tokens. Some were 6 to 10 seconds apart, because the connector suggested polling every 5 seconds while the job was queued.

The fix is to let the host do the waiting. A status check the host makes costs no model tokens. A bounded wait returns one report to the calling model or script. A detached watch can trigger a model continuation after its terminal notice.

## Which wait to use

| The job takes | Use | Model requests while it runs |
|---|---|---|
| Seconds to a few minutes, and the next step needs the result | `wait_for()` inside the script that started the job, or `code_execution__wait_for` | None between checks. Each wait returns when its condition is met, it fails, or its window expires |
| Longer than a few minutes, or an unknown time | `code_execution__watch_job`, then end the turn | None during polling. The terminal notice may be followed by a continuation |
| A loop the script controls (several jobs, a custom condition) | `sleep()` and a status call inside one script | None, for up to 270 seconds per script |

A request made to check a job is the expensive way, whatever the interval: it re-reads the whole conversation to learn one status word.

## `code_execution__wait_for`

Start the job with its provider tool and keep the returned handle. Pass the handle as required by the provider's status tool. Biorouter calls the named status tool on an interval, sleeps between checks without involving the model, and returns one short result.

| Argument | Meaning |
|---|---|
| `tool` | The status tool's full name, `server__tool`, for example `cdwagent__CDW-query_job_status`. It must be a tool the chat could import into an `execute_code` script. |
| `arguments` | The status tool's arguments, for example `{"job_id": "abc"}`. Every check sends the same arguments. |
| `until` | When to stop. Omitted or `"inactive"`: when the result no longer reads as an active job. `"changed"`: when the result changes. `{"pointer": "/status", "values": ["completed", "failed"]}`: when the value at that JSON pointer is one of the values. |
| `timeout_seconds` | How long to wait in all. Default 240, at most 270. |
| `min_interval_seconds` | Seconds between checks. Default 30, at least 10. A longer `recommended_poll_seconds`, `retry_after` or `poll_after` in a status result is used instead. |

A result reads as an active job when it carries an `io.biorouter/operation` envelope (see [Operation outcomes](operation-outcomes.md)) whose status is `queued` or `running`, or a `status`, `state` or `phase` field (on the result or on an object directly inside it) such as `queued`, `running`, `executing` or `streaming`. Words such as `completed`, `failed`, `cancelled` and `timed_out` read as finished. The Developer capability's `shell_status` header is read too. With `"changed"`, fields that move with the clock (`elapsed_seconds`, `heartbeat_age`, `eta_seconds`, poll hints and similar) are ignored, so a job that only reports a newer heartbeat has not changed.

The structured result reports the wait's stop reason in `state` and the provider outcome in `job_state` (`active`, `completed`, `failed`, `cancelled`, `timed_out` or `unknown`). Read separate provider results only after the wait reports `results_ready: true`, which requires confirmed completion and a satisfied wait condition. A validated v1 operation with status `failed` and an explicit `timeout` error kind or code reports `job_state: "timed_out"`. A successful status call can report job failure.

The top-level result includes the check count, elapsed seconds and the last status payload. When that payload exceeds 8 KB, `last_result` is null and `last_result_truncated` is true. `last_result_preview` keeps roughly the first 2 KB and last 6 KB. The stop reasons are:

- **No longer active**, **changed** or **matched**: the observation stopped under the requested condition. A change, pointer match or loss of a recognizable active state can occur without confirmed completion.
- **Not a job**: the first result named no job state. The agent is told to use `"changed"` or a pointer instead.
- **Timed out**: the wait window expired. The provider job may still be running. For a job last observed active, the agent can wait again or use `watch_job`. If a matching watch already exists, the report can include its `watch_id`.
- **Failed**: a status call failed. The result is an error naming the check and the tool's error.
- **Cancelled**: Stop was pressed. The wait ends at once, during a check or a sleep.

**Why 270 seconds.** Every wait inside a turn stops by 270 seconds: `wait_for`, one `sleep()`, a script's whole waiting budget, `workspace_watch`, `workspace_send_prompt` waiting for a final message, and `shell_status`. That is the 300 second per-call timeout (`DEFAULT_EXTENSION_TIMEOUT`) less 30 seconds for the answer, so no wait outlasts a call that has that timeout. Code Execution is an in-process platform extension, `ExtensionManager::dispatch_tool_call` adds no timeout of its own, and each check a wait makes is an ordinary short call to the status tool. The turn is open while it waits, so a message the person sends meanwhile waits too (Stop ends the wait at once). Longer jobs belong to `watch_job`, which ends the turn, so its `min_interval_seconds` keeps a separate cap of 600.

**Status tools that hand out output once.** The Developer capability's `shell_status` returns only what the job printed since the last call, then moves past it, so a later call cannot return that output again. A wait or a legacy shell watch makes those calls itself, so it keeps the new output of every check before the last one (at most 8 KB, keeping the end) and puts it in its result under "Output from the earlier checks", before the last result. Without that, everything the job printed before the final check would be read once and lost. Other status tools return their whole state each time, so nothing extra is kept for them.

Every check goes through the same path as a call an `execute_code` script makes: the boundary refusals, the permission judge, Gate C at dispatch, the secret guard on the arguments and the output redaction. The first check is judged in full; later checks repeat that same admitted call, so they meet the boundary refusals again but not the judge. A person is asked at most once per wait, not once per check. Each check appears in the tool card's executed-calls list.

## `code_execution__watch_job`

Call the watch from a person's chat after starting a job, then end the turn. Durable registration verifies the supplier and writes the watch before returning its ID. Registration can discover the tool schema and does not poll the job. Status polling happens in the daemon and uses no model requests.

| Input | Behavior |
| --- | --- |
| `tool` and `arguments` | Use a fully qualified read-only tool named `status` or ending in `_status` (hyphenated spelling also works), with exactly one opaque string `job_id`. The built-in `code_execution__transfer_status` takes exactly one canonical UUID `operation_id`. Use the top-level watch tool to observe this built-in. |
| `until` | Defaults to `inactive`. Use `changed` to compare with the first successful observation, or provide a JSON pointer and matching values. |
| `min_interval_seconds` | The first check is due immediately. Subsequent checks start at 30 seconds or the supplied minimum and back off toward 5 minutes. Job hints can extend the interval up to 15 minutes. |
| `max_wait_minutes` | Defaults to 60 and caps at 240. The absolute deadline starts at registration and includes daemon downtime. The daemon reports a timeout without making another status call after that deadline. |
| `note` | Up to 500 characters shown with the terminal notice. |
| `cancel` | A watch ID or `all` for the current chat. This cancels observation and leaves the underlying job running. |

The daemon restores a durable watch using its original watch ID, job reference, deadline and session incarnation. A repeated registration of the same tool and reference returns the existing ID. The daemon rechecks the current capability, catalogue, permission policy, endpoint or install provenance, and tool schema before sending the stored reference. A missing or changed source ends the durable watch. Configurations with embedded authentication material and sources without a verifiable identity use process-local observation. A call that needs human approval or a matching tool hook cannot run in the background. Cold recovery uses the recorded provider and the matching extension in the saved roster. Eligible credential-free HTTPS sources and the built-in transfer status can be loaded cold. Local process and frontend sources use process-local observation. Recovering a transfer watch does not start or resume the transfer itself.

The chat shows a queued notice, progress and a bounded terminal outcome. Progress and terminal notices are user-only and use stable message IDs. If delivery is interrupted, the daemon can replay the pending notice under its original ID so it appears once in chat history. A matching JSON value is shown as bounded data. Three consecutive check failures end the observation. The registered watch observes the provider job. A pointer match, changed status or generic finished outcome can require further confirmation of provider success before reading results. Any result or receipt read uses the provider’s own tool.

**Model continuation is best effort.** Once the terminal notice is durably visible, Biorouter can steer a running turn or start an idle turn. It retries a few times when a turn is closing. The continuation carries only the opaque watch ID, typed outcome, and transcript notice ID in an untrusted frame. Match data and the watch note stay in the durable user-only notice. The model can make a fresh authorized status or result lookup. Usage limits, authorization, a closing turn or a daemon interruption can leave the chat idle with the terminal notice available. Recovery replays the notice when needed. It never replays a model continuation or an underlying tool action.

The active-work list gives each live watch a daemon-local cancel handle and shows the durable watch ID in its title. Either cancel entry stops observation only. The active-work button requests cancellation through the live worker, while the tool acknowledges it after removing the saved watch. Stop on the creating turn cancels the watch while that turn is still active. Stop on later turns leaves the watch running. A separate status call in the same chat can retire the watch when it already sees a terminal result or matches the watch pointer. Deleting the chat retires its observations and prevents recovery under a reused ID.

**Process-local observation.** Other status calls, including complex argument objects, job IDs containing a colon or slash, and `developer__shell_status`, use the existing process-local path. It makes a judged check in the creating turn and ends on daemon restart. Shell watches also keep output drained by later checks.

The app or daemon is required for `watch_job`. A standalone CLI session can use `wait_for`.

## Waiting inside a script

Two functions are available inside `execute_code`:

- `wait_for({ tool, arguments, until, timeout_seconds, min_interval_seconds })` does the same wait from a script and returns `{ state, job_state, results_ready, checks, elapsed_seconds, last_result }`. It can also return the matched `value`, `earlier_output` for a tool that hands out output once, or `watch_id` on timeout. The script receives the full accepted `last_result` without the top-level preview. `state` is `finished`, `changed`, `matched`, `not_a_job` or `timed_out`. A failed check throws with a `wait_report` property whose `state` is `check_failed`. `tool` must be one of the script's importable tools.
- `sleep(seconds)` pauses the script without spending tokens. One call may sleep at most 270 seconds.

A script may spend at most 270 seconds in `sleep()` and `wait_for()` together. Past that, `sleep()` throws and says to record what the script has and continue with `code_execution__wait_for` or a new script. The `execute_code` description points longer jobs at `code_execution__watch_job`. Stop ends a sleeping or waiting script at once. While it sleeps or waits, a script hands back the tool-dispatch slot its `execute_code` call holds (the daemon runs at most eight tool calls at once, across every chat), so sleeping scripts never hold up other tool calls; it takes the slot back before it carries on.

```javascript
import { submit_job } from "module_name";
const job = submit_job({ query: "..." });
const done = wait_for({ tool: "module_name__job_status", arguments: { job_id: job.job_id } });
if (done.results_ready) {
  record_result({ job_state: done.job_state, status: done.last_result });
} else {
  record_result({ state: done.state, job_state: done.job_state });
}
```

A background shell job is the exception to `job.job_id`: `shell({ command, background: true })` answers with text ("Started background job job-1. ..."), so the script takes the id from that text and waits on `developer__shell_status` with `{ job_id: "job-1" }`. The `execute_code` description says so, because a model that copied the object form passed an undefined id and got `not_a_job` (live check, 2026-11-12).

```javascript
import { job_status } from "module_name";
let status = job_status({ job_id: id });
while (status.status === "running" || status.status === "queued") {
  sleep(30);
  status = job_status({ job_id: id });
}
record_result(status);
```

Use the host for repeated status checks. A bounded wait returns one report, and a detached watch polls after the turn ends. Its terminal notice can trigger a best-effort model continuation to handle the observed outcome.

## Pacing repeated status checks

Guidance alone does not stop a model that checks too often, so the host also spaces repeated checks. When the same call (same chat, same tool, same arguments) last returned an identified active job and is dispatched again before its interval has passed, the call is held until the interval has passed, then runs. It is never refused.

- **Identified active job** is the repetition guard's own reading: a job id (`job_id`, `operation_id`, `task_id`, `run_id` and similar) beside an active `status`, `state` or `phase`, an active `io.biorouter/operation` envelope, or a running `shell_status` header. A result that merely contains the word "running" is not paced.
- **The interval** is the larger of the configured minimum and the job's own `recommended_poll_seconds`, `retry_after` or `poll_after`. A connector's 5 second hint does not shorten the minimum.
- **The minimum** is `BIOROUTER_STATUS_CHECK_MIN_INTERVAL_SECONDS` in `config.yaml`, default 30. `0` turns pacing off.
- **A hold** is at most 120 seconds and ends at once on Stop. A held call does no work, so it hands back its tool-dispatch slot for the hold (a direct call its own, a script's call the one its `execute_code` call holds), the way a sleeping script does, and takes one back before it runs: eight held checks never hold up every other tool call in the daemon.
- **What the model sees.** A held direct call carries one extra line in its result, saying it was held and pointing at `code_execution__wait_for` and `code_execution__watch_job`. A held call inside a script carries nothing extra in the value the script receives; the script's own result says once how many of its checks were held and for how long. `wait_for`'s and a watch's own checks are never held, because they space themselves, but they are remembered, so a direct check made right after `wait_for` returns is spaced from its last check.
- **Where it runs.** In `ExtensionManager::dispatch_tool_call`'s future, after every admission check and around the existing call (`call_paced_tool`), so it covers the agent loop, `POST /agent/call_tool` and every call a script makes. It adds no dispatch path and reads no privacy state. Code Execution's own tools are exempt.

The records live in memory only, keyed by chat id, tool name and a hash of the arguments, and expire after an hour.

## For extension authors

A job tool helps the host most when its status result:

- carries the `io.biorouter/operation` envelope, or at least a job id and a `status` field using the words above;
- suggests a realistic `recommended_poll_seconds` (30 seconds or more while a job is queued or running, not 5);
- puts the job's final details (row count, output path, error) in the finished result, so `wait_for` and direct status reads can return them.

## Related documentation

- [Operation outcomes](operation-outcomes.md)
- [Steering a running turn](steering-a-running-turn.md)
- [Usage limits](usage-limits.md)
- [Long-running tasks](long-running-tasks.md)
- [Turn cancellation and process reaping](turn-cancellation-and-process-reaping.md)
- [Code Execution](../extensions/built-in/code-execution.md)
- [Todo capability: how progress reaches the checklist](../extensions/built-in/todo.md#how-progress-reaches-the-checklist)
