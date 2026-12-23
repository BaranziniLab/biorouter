# Waiting on jobs

When a background shell command, background tool call or transfer starts and continues running, it returns a structured result with `job_id` and `kind`. A shell job also includes its log path. Keep the ID for the next status check. IDs are scoped to the chat that started the job. A shell command that exits within the two-second start window reports its outcome immediately.

| What you need | How to proceed |
|---|---|
| The current turn needs the result | Call `code_execution__wait_for` with the job ID. Biorouter checks the status and returns one report. |
| The job can finish after the turn | End the turn. On a daemon-backed chat, Biorouter can deliver a finish note automatically. |
| An external tool has its own start and status tools | Wait with a named status tool or register a `code_execution__watch_job` and end the turn. |

## Wait in the current turn

Pass either `job_id` from a Biorouter start result or the qualified `tool` name and its `arguments` for a provider's status call. Named tools must be available to import into Code Execution. Each check uses the same arguments and passes the usual permission and privacy checks.

```json
{"job_id": "job-3", "timeout_seconds": 60}
```

- `timeout_seconds` defaults to 240 and caps at 270. The cap leaves 30 seconds for the answer within a 300-second tool-call timeout.
- `min_interval_seconds` defaults to 30 and has a floor of 10. The job's status can ask for a longer interval.
- `until` defaults to `"inactive"`. Use `"changed"` to detect changes beyond poll hints and timestamps, or use a JSON pointer and matching values such as `{"pointer": "/status", "values": ["completed", "failed"]}`.

The report includes `state` (why the wait stopped), `job_state` (the job's outcome), check count, elapsed time and the last status result. Read separate job results when `results_ready` is true. A changed result or a pointer match alone does not confirm success. A failed status call gives an error. A timed-out wait leaves the job running, and a message you send to steer the turn ends the wait with `state: "steered"` while the job continues. Stop ends the wait. Use the job's cancellation tool if you want to cancel the job itself.

A large top-level status result is replaced with a bounded head and tail preview. For shell jobs, each status check consumes new output. The wait retains up to 8 KiB from earlier checks alongside the last status. The shell log is also available. Use `shell_status` for a direct status read and `shell_kill` to stop a background command. A blocking `shell_status` call has a 270-second ceiling and can be ended with Stop.

## Get a finish note

In a daemon-backed user chat, a tracked job that finishes after you start it can resume an idle chat, steer a running turn, or leave a note. Biorouter delivers at most one finish note. It includes the job ID, outcome, elapsed time and where to read the result. Job output stays in the log or the job's result. If the chat already saw the final status through a wait or a status check, Biorouter skips the note. Stopping the creating turn can leave a stored note without resuming the chat. Other session types can receive a stored note while idle. Standalone CLI chats can wait for a job, and `biorouter run` prints IDs for its jobs that are still running when the run ends.

**A chat is woken only by work that could reach what its model reaches.** Biorouter records the privacy tier of the call that started a job or set a watch. If the chat has moved to a private model since, or is marked private, work that was started without private reach does not wake it. This covers a job started while the chat used a public model, one started by a direct tool call to the daemon, and a watch saved by a version that did not record the tier. No turn starts, a running turn is not steered and no note is added for the model. The chat shows one notice to you that a job has ended and that it was not resumed. Send any message to continue. A job a private chat starts itself wakes it as before.

## Watch an external job

Use `code_execution__watch_job` with a named status tool for jobs outside the Biorouter job contract. Supplying a tracked `job_id` to `watch_job` confirms the existing finish note arrangement. A separate watch is unnecessary.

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

**Model continuation is best effort.** Once the terminal notice is durably visible, Biorouter can steer a running turn or start an idle turn. It retries a few times when a turn is closing. The continuation carries only the opaque watch ID, typed outcome, and transcript notice ID in an untrusted frame. Match data and the watch note stay in the durable user-only notice. The model can make a fresh authorized status or result lookup. Usage limits, authorization, the [privacy tier the watch was set on](#get-a-finish-note), a closing turn or a daemon interruption can leave the chat idle with the terminal notice available. Recovery replays the notice when needed. It never replays a model continuation or an underlying tool action.

The active-work list gives each live watch a daemon-local cancel handle and shows the durable watch ID in its title. Either cancel entry stops observation only. The active-work button requests cancellation through the live worker, while the tool acknowledges it after removing the saved watch. Stop on the creating turn cancels the watch while that turn is still active. Stop on later turns leaves the watch running. A separate status call in the same chat can retire the watch when it already sees a terminal result or matches the watch pointer. Deleting the chat retires its observations and prevents recovery under a reused ID.

**Process-local observation.** Other status calls, including complex argument objects, job IDs containing a colon or slash, and `developer__shell_status`, use the existing process-local path. It makes a judged check in the creating turn and ends on daemon restart. Shell watches also keep output drained by later checks.

The app or daemon is required for `watch_job`. A standalone CLI session can use `wait_for`. A chat hosted over [ACP](../integrations/acp.md#tools-that-need-the-app), in an editor or a notebook, is not offered `watch_job`.

## Waiting inside a script

`wait_for({...})` takes the same selector as the tool and returns the wait report. The script receives the full accepted `last_result`. A failed check throws with a `wait_report` property. `sleep(seconds)` and `wait_for()` share a 270-second budget per script. A message you send to steer the turn ends the current wait and spends the remaining budget, so subsequent waits cannot keep the steer queued. Stop cancels a sleeping or waiting script. The script parks its tool-dispatch slot while it waits.

```javascript
import { shell } from "developer";
const job = shell({ command: "sleep 3; echo done", background: true });
const done = wait_for({ job_id: job.job_id });
record_result({ state: done.state, job_state: done.job_state });
```

## Pacing repeated status checks

Guidance alone does not stop a model that checks too often, so the host also spaces repeated checks. When the same call (same chat, same tool, same arguments) last returned an identified active job and is dispatched again before its interval has passed, the call is held until the interval has passed, then runs. It is never refused.

- **Identified active job** is the repetition guard's own reading: a job id (`job_id`, `operation_id`, `task_id`, `run_id` and similar) beside an active `status`, `state` or `phase`, an active `io.biorouter/operation` envelope, or a running `shell_status` header. A job start carrying `io.biorouter/job` does not count as a status observation.
- **The interval** is the larger of the configured minimum and the job's own `recommended_poll_seconds`, `retry_after` or `poll_after`. A connector's 5 second hint does not shorten the minimum.
- **The minimum** is `BIOROUTER_STATUS_CHECK_MIN_INTERVAL_SECONDS` in `config.yaml`, default 30. `0` turns pacing off.
- **A hold** is at most 120 seconds and ends at once on Stop. A held call does no work, so it hands back its tool-dispatch slot for the hold (a direct call its own, a script's sequential call the one its `execute_code` call holds, and a parallel call its own), the way a sleeping script does, and takes one back before it runs: eight held checks never hold up every other tool call in the daemon.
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
- [Keeping the prompt cache during long waits](../providers/anthropic-models.md#keeping-the-prompt-cache-during-long-waits): what a waiting chat sends on your Anthropic key
- [Long-running tasks](long-running-tasks.md)
- [Turn cancellation and process reaping](turn-cancellation-and-process-reaping.md)
- [Code Execution](../extensions/built-in/code-execution.md)
- [Todo capability: how progress reaches the checklist](../extensions/built-in/todo.md#how-progress-reaches-the-checklist)
