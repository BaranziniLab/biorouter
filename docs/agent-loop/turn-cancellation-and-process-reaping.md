# Turn cancellation and process reaping

> **What this is.** The contract that makes Stop actually stop things: how a cancelled turn reaches a running OS process, why every link in that chain is cooperative, and the three rules a change to any link must not break.
> **Status:** Current. Describes the code as it ships — `routes/reply.rs`, `workspace/turn.rs`, `agents/stopped_turn.rs`, `agents/open_turn.rs`, `biorouter-acp/src/ending.rs`, `agents/mcp_client.rs`, `agents/code_execution_extension.rs`, and `biorouter-mcp/src/developer/{shell,rmcp_developer}.rs`. Written up after [#72](https://github.com/BaranziniLab/biorouter/issues/72), where one link was severed and Stop left a filesystem scan running.
> **Audience:** anyone touching the cancel path, the MCP client, or how the Developer capability spawns processes.

## The chain

Stop is a **cooperative** signal all the way down. Nothing in this path is a forced abort, and that is deliberate — the only thing that can kill a child process is code that runs, and an aborted future does not run.

```mermaid
flowchart TD
    A["POST /agent/cancel<br/>(Stop in the desktop UI)"] --> B["AppState::cancel_turn<br/>trips the turn's CancellationToken"]
    B --> C["the agent loop's tool dispatch<br/>observes the token"]
    C --> D["mcp_client::await_response<br/>cancelled branch"]
    D --> E["notifications/cancelled<br/>sent to the extension"]
    E --> F["DeveloperServer::on_cancelled<br/>cancels the per-request token"]
    F --> G["execute_shell_command's<br/>cancel branch"]
    G --> H["kill_process_group:<br/>SIGTERM then SIGKILL to -pid"]
```

A nested call — the model runs `developer/shell` from inside a `code_execution` script — adds one hop. `code_execution` re-enters `ExtensionManager::dispatch_tool_call` from its own tool-handler task, so links C through H repeat *inside* that task, with the same token.

There is a second, independent trigger for F→H. `POST /agent/stop` does two things: it cancels the turn (the chain above) and it evicts the session, which drops the extension and closes its transport. Those race. rmcp gives every tool call a request-scoped `CancellationToken` descended from the serve loop's, and the running service holds a drop guard on that chain, so the token trips exactly when the connection goes away. The shell tool watches it alongside the notification-driven one, and either reaches the same kill. Relying on the notification alone left the command running whenever teardown won.

## Rule 1 — never abort a future that owes a cancellation downstream

The link that broke in #72 was C→D. `handle_execute_code` called `tool_handler.abort()` the instant the token tripped. The handler task was parked inside the nested dispatch, and that dispatch is the only thing that sends `notifications/cancelled` to the Developer capability. Aborting it dropped the future before it could send, so `on_cancelled` never fired and the command kept running with nobody waiting for it.

Both futures wake from the same token, so which one won was a scheduling race — roughly one orphan in four on a multi-threaded runtime, and every time on a single-threaded one. That is what "cancel does not *reliably* stop it" looks like in practice, and why an intermittent orphan is not a flake to be retried but a dropped link.

The shape that works: the cancelled side **stops taking new work** and returns on its own, and its owner **awaits it with a bound** rather than aborting it. `run_tool_handler` selects on the token at the top of its loop; `wind_down_tool_handler` waits `NESTED_CANCEL_GRACE` and only then aborts. In the normal case the wait is microseconds; the bound exists solely so a script that swallows the cancellation errors cannot hold Stop open.

## Rule 2 — killing a child does not kill its descendants

On Unix, signalling a pid signals that process only. `sh -c 'worker &'` leaves `worker` behind, reparented to init. This is why the shell tool spawns with `process_group(0)`: the shell's pid is also its process-group id, so one `kill(-pid, …)` takes the whole tree.

`tokio::process::Command::kill_on_drop(true)` does **not** do that — it signals the direct child only. It is a useful backstop against leaking one process, not a tree reaper. Two things close the gap:

- `kill_process_group` on the cooperative paths (cancellation, the foreground budget): SIGTERM, a grace pause, then SIGKILL, all to `-pid`.
- `ProcessGroupReaper`, an RAII guard armed around the child, for the paths where the tool's future is dropped without any cancellation — an outer layer giving up, a task aborted. It SIGKILLs the group from `Drop`, with no grace pause, because `Drop` must not sleep and nobody is left to read the output.

The guard is not a substitute for the token chain: an extension's request task is a detached `tokio::spawn`, so tearing the connection down does *not* drop its future. That path needs rule 1's cooperative token, which is why the shell watches rmcp's request-scoped one too.

The reaper is **disarmed** the moment the child has been waited on or explicitly killed. After a reap the pid can be recycled, and a negative-pid signal would then land on a stranger's process group. Any new exit path from `execute_shell_command` has to keep that pairing.

## Rule 3: the shell's exit ends the command, not its pipes

`execute_shell_command` waits on the shell itself, never on end of file on its output pipes (issue #536). A process the shell started with `&` inherits those pipes and can hold them open for as long as it runs: under bash the subshell of `cd x && nohup job > log 2>&1 &` holds them, and under any shell `nohup job &` writes into them. The call used to wait for end of file first and for the shell second, so such a command blocked until the job ended or the foreground budget killed it together with the job. Waiting on the shell also keeps the budget over a shell that closes its own output and runs on.

A `ForegroundReader` reads the pipes in its own task and keeps the lines in a capture the select arms share:

- When the shell exits, the call waits `FOREGROUND_PIPE_GRACE` (2 s, the background supervisor's grace) for end of file. A normal command reaches it in milliseconds and returns its whole output, with every line streamed. The reader sends each line to the client as it reads, so on a busy machine it can be behind when the grace ends, with the shell's own last lines still in the pipe. The call then stops streaming and reads on until the pipes have been empty for `FOREGROUND_PIPE_EMPTY` (250 ms) since the exit, or until more than two pipes can hold has been read, so a leftover process that never stops printing cannot hold it. Only then does it freeze the capture, return what it holds and append a note that does not name `shell_status`, because the leftover process is not a background job.
- When the budget kills the group, the call waits the same bounded grace and returns a bounded preview of the first and last lines in the error, with the envelope `{kind: timeout, retryable: false}` (issue #537). A descendant that left the group can hold the pipe with no end of file, so the wait is never unbounded.
- After the call returns, the reader goes on reading and discards what it reads, so a late writer is not stopped by a closed pipe, until an absolute deadline `FOREGROUND_QUIET_DRAIN` (30 s) after the shell's exit or kill was observed. Then it closes the pipes. A writer that writes after that gets a broken pipe, and the note says so.
- Every exit path, a dropped future included, releases the reader to the server's `ForegroundDrains`, which keeps at most `FOREGROUND_QUIET_DRAINS_MAX` (16) at once and aborts them all when the server is dropped. A call that would be one more closes its pipes at once and says so in the note.

On Windows tokio reads a child's pipe on a blocking thread, and aborting the task does not cancel a read already in progress: the pipe stays open until that read returns, which is when the writer next writes or exits. This path has not been verified on native Windows.

## What a regression looks like

An orphan is invisible from inside the process that created it: the turn ends, the UI goes idle, and the only trace is a running process and — as in the #72 report — a tool request in `logs/llm_request.*.jsonl` with no matching entry in `session.json`.

So the tests assert on the OS, not on the code. Each one runs a real command that forks a real grandchild which sleeps and then writes a marker file; the test cancels or drops, waits past the sleep, and asserts the marker never appears. A test that only checks the tool call returned quickly passes with the bug intact — the call returning is exactly what happens while the process keeps running.

- `crates/biorouter/tests/nested_shell_cancellation.rs` — both dispatch paths and the teardown trigger, end to end through a real `ExtensionManager`.
- `dropping_the_shell_future_reaps_the_whole_process_tree` (in `rmcp_developer.rs`) — the drop path, with no cancellation involved at all.
- `a_foreground_command_is_killed_when_it_blows_its_budget` — the budget path.
- The `issues536_538` and `foreground_pipes` modules in `rmcp_developer.rs`: a shell that exits while a job holds its pipe returns early and the job's late write survives, closed pipes do not suspend the budget, a killed command returns an output preview with a non-retryable envelope, and a released reader closes its pipe at its deadline.

## What a stopped turn leaves in the transcript

Stopping the work is half of Stop; the other half is that the chat **remembers** it was stopped. Until release 1.90.4's QA (item 7) it did not: the reply loop writes an iteration's rows only when the iteration ends, and the detached runner (`workspace/turn.rs::drive_stream`) drops the reply stream the instant the token trips. So the half-reply the user had been reading was never stored, and the only sign of the interruption was a renderer-only "Stopped." line on a five-second timer. A reload, a second window and History all showed a chat ending on the user's message.

The runner now settles a stopped turn the way it already settled the steers the turn had accepted — it hands the agent what the dropped stream can no longer write, before the turn guard retires, in this order:

1. **The prose the reply had streamed** (`Agent::settle_stopped_reply`, deciding through `agents/stopped_turn.rs`). Only the text is kept: it is what the user read, and a Stop-and-Send correction needs the model to see what it corrects. Thinking blocks and tool calls from the unfinished iteration are dropped, because a provider refuses to replay a thinking block whose signature never arrived or a tool call with no result — the same line `SignedStreamTruncated` draws. A row the store already holds is never written twice.
2. **The steers the turn had accepted**, as before.
3. **A note saying the turn was cancelled** (`Agent::record_turn_stopped`, below). It is published on the session bus, so a window following the chat live receives it.

`POST /agent/cancel` returns those rows as `stop_messages` when it cancelled a running turn and waited for it to settle. The desktop merges them into the transcript after abandoning the turn's stream, so the window that pressed Stop shows exactly what a reload will, whether or not the notice's own frame arrived first. The renderer draws a stored notice with `ChatTurnStopped`, the same line a confirmed Stop always drew; the transient `stopConfirmed` line remains only as the fallback for a cancel that returned no record.

### The cancel note

Every surface the person can cancel a turn from leaves the same note at the point of the cancel: Stop on the desktop and on a `biorouter serve` page, `biorouter session cancel` (all three through `POST /agent/cancel`), `POST /agent/stop`, the terminal's classic view and full screen view, Cancel on a `biorouter web` page, an editor's `session/cancel` over ACP, and a Crew task its owner cancels. It reads "The person canceled this turn before it finished." (`stopped_turn::TURN_STOPPED_NOTICE`, mirrored in `turnStoppedNotice.ts`).

The note is a record, not a guard (owner ruling, 2026-11-17). It is there so the agent on its next turn, and anyone reading the chat later, can see that a cancel happened at that point. It states a fact and tells the model nothing: not to ignore, drop or answer the earlier request, and not to resume it either. The next message decides that.

It is stored as the agent's own text, which both the person and the model read: the person sees it in the transcript, on reload and in History, and the model reads it on its next turn. A system notification would not reach the model, because every wire format drops those, so the note is not one, and it is not a user-only notice either. It takes the place of the reply the turn did not finish. When the reply had streamed some prose, the prose and the note are two agent rows in a row, which `fix_conversation` sends as one reply, so the next request carries the note exactly once; after that prose the note opens a new paragraph, so it never runs on from the cut-off sentence. Storing it is a message like any other, so it stamps the chat's activity (R-30). The desktop draws it with `ChatTurnStopped`, the quiet line a confirmed Stop shows live, in the note's own words.

Three things leave no cancel note. A cancel that lands after the turn finished cancels nothing: the turn has already left `drive_stream`, and its reply is whole. A steer (`POST /interrupt`) adds the person's words to the running turn and is never a cancel. And a turn something other than the person cancelled (another agent's `workspace_close`, the chat that started a subagent, a monitor, the orphan reaper, a Crew task's time limit) ends on the short "Stopped." line every stopped turn used to end on, for people only, because the note would say the person did something nobody did. The doors that cancel for the person say so as they cancel (`state::CancelledBy::Person`), and the runner reads it when it settles the turn.

### A turn that ended with its process

The reply loop stores a step's rows when the step ends, so a turn that is cut off leaves a chat whose last row is the person's message or a tool's result. The next message then followed that row, `fix_conversation` merged the two user rows, and the model read one request and could run the old one again.

Such a turn ends on "Note from Biorouter, not from the assistant: Biorouter stopped while a step of this turn was running. That step came after the ones above and is missing from this chat, but it had started and may have had effects. The assistant must not say that it did not run: it should check, or say that it cannot tell." (`stopped_turn::TURN_CUT_OFF_NOTICE`, mirrored in `turnStoppedNotice.ts`), a row of the same kind as the cancel note, drawn the same way, and for the same reason: a record that keeps the two requests apart. It is stored before the chat's next message, by `Agent::reply`, so every surface has it: the desktop and `biorouter serve`, the terminal, ACP, an application, a scheduled run's chat and a subagent's. It is not stored when the chat is opened, because opening a chat is not activity in it (R-30), and not when the next message is refused.

**Why it names the missing step.** The words are for the model. A tool call is stored together with its result, so the call that was running when the turn ended is not in the chat. With the note's first wording ("Biorouter stopped before it finished this turn. Some of its steps may have run."), a model that was asked about the old request answered that it never ran the command, which it had started. It still did so when the note named a missing step, if the chat held a first try of the command that a check had refused with "Not run", and it called the note a wrong reply of its own. So the note says that it is not the assistant's, that the step came after the ones above, and what not to claim about it. It does not tell the model to go on with the old request: the next message is a request of its own. The desktop's line holds one row, so there the person still reads the first wording. Chats that hold it are still recognized. Try a new wording on a real model before you change it, because words that sound just as clear did not stop the false answer.

**The mark.** The chat's rows cannot say that a turn was cut off. After a compaction a finished chat ends on the person's message as well, and so does a turn that another process still runs. So a turn keeps a mark while it runs (`agents/open_turn.rs`): a file for the chat in `open-turns/` beside the session database, holding the id of the turn's message and locked by the process that runs the turn. The operating system lets go of the lock when that process ends, however it ends. The next message reads it:

| The mark | What happened | What the model reads before the next message |
|---|---|---|
| none, or empty | The turn finished, or stopped by itself with a notice (a usage limit, a denied approval). | Nothing more. |
| locked | Another process still runs the turn. | Nothing more. |
| open | The turn's process ended or was told to end, or the turn's stream was dropped and nobody had canceled the turn. | The note above, which the person sees too, unless the process stored it as it ended. |
| told | The turn failed or was canceled, and the person was shown so. A compaction that failed before the first request is such a failure. | A cancel note that is there already, or "Note from Biorouter, not from the assistant: this turn ended while a step of it was running. That step came after the ones above and is missing from this chat, but it had started and may have had effects. The assistant must not say that it did not run: it should check, or say that it cannot tell." (`TURN_ENDED_EARLY_NOTICE`), which only the model reads. |

So code that drops a turn's stream on purpose cancels the turn's token first, as an application does when a consulted worker passes its deadline (`run_until` in `routes/apps.rs`). Without that, the chat says that Biorouter stopped. `biorouter acp` does the same when a WebSocket client goes away in the middle of a turn, and when it cannot pass a step on to its client and answers the prompt with an error (`on_queued_prompt` and `on_prompt` in `biorouter-acp/src/server.rs`). Over stdio, closing stdin alone does not end a running turn or a background job. A signal does. Without one the process waits up to 30 seconds for the turn's answer and then exits, and a background job goes on after that. The mark of a turn that had not finished stays open, because Biorouter did stop.

When a note is due and the chat cannot be read or does not take it, the message is refused before it is stored: "This message was not sent, because Biorouter could not update this chat. Send it again." The mark stays as it is, so the message sent again gets the note. Letting the message through would run the old request again, and would lose the mark for good.

A turn gets one note at most, and none when its last row is the agent's own reply. The same message sent again (Retry) goes on with its turn and gets none. A copy, a branch or an import of a chat has an id of its own and so no mark, and deleting a chat deletes its mark. The note carries the time of the turn it closes, so editing the next message keeps it and editing the turn's own message removes it.

Known limits:

- **A chat that an older version cut off** has no mark. Its next message still follows the old one directly.
- **A chat that is copied, branched, exported or imported whole** after its turn was cut off and before its next message. The new chat gets the rows and not the mark, so its next message follows the old one directly too. The original chat still gets its note.
- **Two processes that run one chat at once**, such as the desktop app and a terminal. Only the turn that started first holds the mark. If the other one is cut off, nothing says so. If the first one is cut off, its note is stored before the chat's next message, which can be far below the turn it is about, and it is not stored when the chat already ends on the other one's reply.

**When `biorouter acp` is told to end.** On `SIGTERM` or `SIGINT` (`biorouter-acp/src/ending.rs`) it does not leave the note to the next message. It stops every turn as a Stop does, stores the note in place of the cancel note, ends the background jobs, and kills any command that is still there after two seconds. A signal that arrives together with the end of the connection counts as first. Nobody canceled any of this work, so none of it is recorded as canceled (`stopped_turn::process_ends`). A background tool job ends as interrupted, as it does when the process dies. A turn's mark stays open, so when the store does not take the note in time, the chat's next message brings it and the person still sees it. A program that a background job started can outlive the job's shell, so it also waits until those have ended (`stopped_jobs_still_run` in `developer/background.rs`). It waits up to three seconds for turns and commands, and up to one more to stop a local model server, inside the five seconds clients such as Jupyter AI allow.

Tests, most of them at the request that reaches the provider: `cut_off_turn.rs` in `biorouter` (each ending, a chat after a compaction, a turn in another process, Retry, a refused message, a store that fails for a moment, an edit), `cut_off_turn_daemon.rs` in `biorouter-server` and `acp_told_to_end.rs` in `biorouter-cli` (the real binaries, told to end and killed, a store that takes nothing in time, a background tool job, and a client that goes away), `test_acp_a_failed_prompt_and_the_next_message_are_two_requests` and `a_turn_that_cannot_be_passed_on_was_not_cut_off` in `biorouter-acp`, `a_worker_that_ran_past_its_deadline_was_not_cut_off` in `routes/apps.rs`, and the unit tests in `open_turn.rs`, `ending.rs` and `stopped_turn.rs`.

### Scope and tests of the cancel note

The reach gate on `/agent/cancel` (SD-11) is unchanged. Tests: `cancelled_turn_note.rs` in `biorouter` (one note, read once by the next request, with or without a half reply), `cancelled_turn_note_routes.rs` in `biorouter-server` (each door, the steer, and a cancel after the end), `test_acp_cancel_leaves_one_cancel_note` in `biorouter-acp`, `a_turn_the_page_canceled_ends_on_the_cancel_note` in `commands/web.rs`, `a_stopped_turn_keeps_the_text_it_streamed_and_says_it_was_stopped` and `a_turn_that_finishes_on_its_own_records_no_stop` in `workspace/turn.rs`, `a_settled_cancel_hands_back_the_rows_the_stop_wrote` in `routes/reply.rs`, and the stored cancel note cases in `ChatTurnStopped.test.tsx`.

## Related documentation

- [Developer capability](../extensions/built-in/developer.md) — the user-facing rules for foreground vs background commands and the foreground budget.
- [Code Execution capability](../extensions/built-in/code-execution.md) — the nested-dispatch path that adds the extra hop.
- [Environment variables](../configuration/environment-variables.md#foreground-shell-budget) — `BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS`.
- [Agent workspace control](designs/agent-workspace-control.md) — the plan of record for the `active_work` view that lists running work, including foreground commands.
