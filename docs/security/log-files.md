# Biorouter's own log files

> **What this is.** What Biorouter writes to its log folder, what it leaves out, who can read the
> folder, and how long the files stay.
> **Status:** Current.
> **Audience:** anyone who runs Biorouter, and developers who add a log line.

Biorouter keeps its logs in `~/.local/state/biorouter/logs` on macOS and Linux, and in
`%APPDATA%\UCSF\biorouter\data\logs` on Windows.

| In the folder | Written by | Holds |
|---|---|---|
| `server/<date>/` | the desktop app's daemon and `biorouter serve` | What the program did, as text |
| `cli/<date>/` | `biorouter` in a terminal, and ACP clients (`…-acp.log`) | The same, as one JSON object a line |
| `llm_request.0.jsonl` to `llm_request.9.jsonl` | every chat | The last ten requests to a model |

## What a log leaves out

The `server` and `cli` logs hold no conversation, message, tool argument or tool result. A line can
name a chat's id, a folder, a tool, a length, a time or an error code. The text stays in the chat.
When a workflow's own command fails, the log says how it ended. The chat shows the command and what it
printed, and a schedule keeps them as its last error.

When a model provider or an extension reports a failure of its own, such as a wrong key or a server
that did not start, its message can be in the log as it was sent.

The ten request logs are different: they are the record of what was sent to a model. For a public
model they hold the whole request and the reply. For a private model they hold the model, the times
and the token counts, and neither the request nor the reply.

Logs written before version 1.96.1 can hold chat text. Biorouter starts each newer log with the line
`{"biorouter_log_format":2}`, and [Diagnostics](../troubleshooting/diagnostics-and-bug-reports.md)
leaves out every `server` and `cli` log without it. To remove the older ones sooner than Biorouter
does, see [How long the files stay](#how-long-the-files-stay).

`RUST_LOG` replaces the default filter. With a wide setting such as `RUST_LOG=debug`, libraries that
Biorouter uses write lines of their own, and some of those quote messages. Remove the setting when
you are done, and treat the logs from that time as you would the chats.

## Who can read the folder

- **Other accounts on the computer cannot.** On macOS and Linux the folders have mode `0700` and the
  files `0600`. Biorouter tightens what an earlier version left when it next starts. On Windows the
  profile folder's permissions keep other accounts out.
- **An agent cannot.** The folder covers every chat on the computer, so a tool call that names it is
  refused, for every model and in every permission mode, as one that names the session database is.
  The refusal asks for Diagnostics instead. This is a guard against accidents. It reads the path a
  call names, and it is not a sandbox.
- **You can.** To send someone the part that concerns one chat, save
  [Diagnostics](../troubleshooting/diagnostics-and-bug-reports.md) and read it first.

## How long the files stay

- One log file grows to 20 MB, or to the end of the day, and the program goes on in the next.
- One running program keeps 100 MB of its own logs, and none older than two weeks. Past either limit
  it removes its own oldest file.
- When Biorouter starts, it removes a day's folder two weeks after the last file was added to it. It
  did so before version 1.96.1 as well.
- The eleventh request log replaces the oldest.

These limits are the only thing that removes a log. To remove older logs yourself, quit Biorouter and
delete the `server` and `cli` folders.

## For developers

- `LogFile` in `crates/biorouter/src/logging.rs` writes both logs. Use `private_file_options` and
  `create_private_dir` from the same file for anything else that goes in the folder.
- Log an id, a kind, a count or a length. Do not log an error's text where the error can quote what
  it could not read, as a JSON error does, or what it ran, as the error of a workflow's command does.
  That holds for every caller that passes the error on. For a run started by hand, log
  `SchedulerError::run_failure_for_log`.
- Write with `tracing`, never `eprintln!`. The desktop app keeps the daemon's error output in a log of
  its own.
- Change `FORMAT_LINE` in the same file when what a log may hold changes. Diagnostics then leaves out
  the logs written before.
- `#[instrument]` records every argument it is not told to skip, on every line written while the
  function runs. Use `skip_all` and name what a line needs in `fields(..)`. A test reads every
  `#[instrument]` in the workspace.
- `Session` prints its id, its type and its number of messages, whatever the format.
- A library's warnings reach the log too. `LIBRARY_DIRECTIVES` leaves out those that quote a tool.

The tests send a real `biorouter run`, a real `biorouter acp` and a real `biorouterd` through a chat
with marked words in the prompt, the tool arguments, the tool results and the answer, then look for
the words in every log file. They also run a schedule by hand on a real `biorouterd`, with a workflow
command that prints a marked word and fails:

```bash
cargo test -p biorouter-cli --test chat_text_stays_out_of_logs
cargo test -p biorouter-server --test chat_text_stays_out_of_logs
cargo test -p biorouter --lib -- logging:: session_store diagnostics scheduler:: recurring
```

## Related documentation

- [Diagnostics and bug reports](../troubleshooting/diagnostics-and-bug-reports.md): the file that collects one chat's part of these logs.
- [Private session history](session-storage.md): who can read the chats themselves.
- [Tool routing](../agent-loop/tool-routing.md): the `tool_result` line written for each tool call.
