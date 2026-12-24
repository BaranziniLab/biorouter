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
| `llm_request.0.jsonl` to `llm_request.9.jsonl` | chats on most model providers, but not on Claude Code, Codex, Venice or a decision model | Facts about the last ten requests to a model, without their text |

## What a log leaves out

The `server` and `cli` logs hold no conversation, message, tool argument or tool result. A line can
name a chat's id, a folder, a tool, a length, a time or an error code. The text stays in the chat.
When a workflow's own command fails, the log says how it ended. The chat shows the command and what it
printed, and a schedule keeps them as its last error.

An extension's launch arguments and a hook's command can hold a key. When Biorouter checks an extension
for malware before it starts, the log gives the extension's name and either where its packages come from
(npm or PyPI) or its program and the number of arguments. It names a package only when the check
blocks it. For a hook the log names the event, the time limit and the length of the command. A hook
that fails is named by its number among the hooks of that event, for example `hook 2 of 3`.

Where the text of a failure can quote what was being read or sent, Biorouter's own lines give its kind
instead:

| What failed | What the log gives |
|---|---|
| A request to a model provider or a sign-in service | The class of the error, or the HTTP status and the error code. For a sign-in service it can also be its host, or the entry its answer lacks |
| A file or setting that does not parse (configuration, hooks, a workflow, a schedule) | The name of the file or setting, the kind of mistake, and the line and column where they are known |
| A task inside Biorouter that stopped | That it was cancelled or that it panicked |
| A kind of error Biorouter does not know | `unknown` |

A failed request in a chat or a failed run is still shown in the app or the terminal, and a schedule
keeps its last error. The reasons for some other failures are not shown there. The log says what failed
and gives a kind, a place or a code, and the words themselves are kept nowhere. These are among them:

| Not shown anywhere else | What to do |
|---|---|
| What a hook writes to stderr, unless it blocks with it (exit code 2) | Run the hook's command by hand, with an input like the one in the [hooks reference](../agent-loop/hooks/hooks-reference.md#command-hook-contract) |
| Why a hooks file does not load | Look at the place the log names: the event, the group and the hook, or the line and column |
| Why a model provider's sign-in could not be refreshed | Read the HTTP status in the log, and the error code when there is one, and sign in again |
| Why a provider did not give the app its list of models | Read the HTTP status or the class of the error in the log, then check the provider's address and key |

Other messages are in the log as they were written, these among them:

- what an extension says about its own failure, such as a server that did not start;
- what the operating system or the network says, which can name a file or a host;
- what the database of the chats says, such as that it is locked or full, which can name a table or a
  column.

The ten request logs hold no request and no reply either, whichever model the chat uses. Each one holds
the chat's id, the model and its settings, how long the request took, the token counts, and the sizes of
the request and the reply. When the request failed, it can also hold the class of the error and, for a
failed connection, the host and the cause.

A request log from before version 1.89.0 holds the whole request and the reply. It stays until ten newer
ones have replaced it, and Diagnostics leaves it out.

A `server` or `cli` log from before version 1.96.1 can hold chat text. Biorouter starts each newer one
with the line `{"biorouter_log_format":2}`, and
[Diagnostics](../troubleshooting/diagnostics-and-bug-reports.md) leaves out every one without it. To
remove the older ones sooner than Biorouter does, see
[How long the files stay](#how-long-the-files-stay).

The desktop app also keeps a log of its own, `main.log`, in the `logs` folder of its application data. It
holds what the app did and what the daemon printed. The app's own lines give a message's length, a link's
kind or host, and an error's class and codes in place of the text. For a crash and some other failures they
also give the functions and files the error came from. Two kinds of line keep an error's words:

- a line from the update library keeps the first line of the error, with each link cut to its host;
- a line about a terminal module that did not load keeps what the loader said, which can name a file.

A line from before version 1.96.1 can hold the first message of a new window, or a whole link with a
shared chat's address, a workflow or an extension's settings in it.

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
delete the `server` and `cli` folders and the `llm_request` files.

## For developers

- `LogFile` in `crates/biorouter/src/logging.rs` writes both logs. Use `private_file_options` and
  `create_private_dir` from the same file for anything else that goes in the folder.
- Log an id, a kind, a count or a length. Do not log an error's text where the error can quote what
  it could not read, as a JSON error does, or what it ran, as the error of a workflow's command does.
  That holds for every caller that passes the error on. For a run started by hand, log
  `SchedulerError::run_failure_for_log`.
- `biorouter::logging` turns an error into what a log may say of it: `error_kind` for an
  `anyhow::Error`, `json_error`, `yaml_error` and `template_error` for a parser's, `provider_error`,
  `request_error` and `refusal` for a provider's, and `task_error` for a task that did not finish.
  `ConfigError::for_log` does the same for a setting.
  `biorouter-mcp` has `error_kind`, `json_error` and `yaml_error` in `log_text`.
- Where an error is turned into a string on its way to a log, keep the original as its cause, or wrap it
  in `Unreadable`. `error_kind` cannot name a string, and writes `unknown`.
- Write with `tracing`, never `println!` or `eprintln!`. The desktop app keeps what the daemon prints in
  a log of its own. A panic prints its message there, so do not put a person's text in one.
- In the desktop app, use `errorKind`, `errorTrace` and `linkForLog` from
  `ui/desktop/src/utils/logText.ts`. `mainLog.sourceGuard.test.ts` in the same folder reads every log
  call of the main process. It refuses one that passes what a `catch` was given, or a value whose name
  says it holds a text, a link, a setting or an error. It reads names, not values, so a text with a
  neutral name gets past it.
- Change `FORMAT_LINE` in `crates/biorouter/src/logging.rs` when what a `server` or `cli` log may hold
  changes. Diagnostics then leaves out the logs written before.
- `#[instrument]` records every argument it is not told to skip, on every line written while the
  function runs. Use `skip_all` and name what a line needs in `fields(..)`. A test reads every
  `#[instrument]` in the workspace.
- A provider opens its request log with `RequestLog::start`. That is not told the model's tier, so it
  leaves the text out for every model, and `provider_tier` in the file always reads `private`.
  `RequestLog::start_with_tier` would write the text for a public model. No provider calls it, and a test
  holds that, because this page and the website's section on request logs
  (`docs/website/pages/providers.html`) say that the text is not there.
- `Session` prints its id, its type and its number of messages, whatever the format.
- A library's warnings reach the log too. `LIBRARY_DIRECTIVES` leaves out those that quote a tool.

The tests send a real `biorouter run`, a real `biorouter acp` and a real `biorouterd` through a chat
with marked words in the prompt, the tool arguments, the tool results and the answer, then look for
the words in every log file, the request logs included, and in what `biorouterd` prints. They also run
a schedule by hand on a real `biorouterd`, with a workflow command that prints a marked word and fails,
and hold a chat with a provider whose error quotes the request. The library tests give a parser, a
setting, a hook or a provider's reply a marked word, and hold that the log line is written without it:

```bash
cargo test -p biorouter-cli --test cli_keeps_chat_text_out_of_logs
cargo test -p biorouter-server --test daemon_keeps_chat_text_out_of_logs
cargo test -p biorouter --lib -- logging:: session_store diagnostics scheduler:: recurring out_of_the_log is_logged_by is_logged_without is_reported_by
cargo test -p biorouter-mcp -p biorouter-server -p biorouter-cli --lib -- log_text out_of_the_log is_logged_by
```

## Related documentation

- [Diagnostics and bug reports](../troubleshooting/diagnostics-and-bug-reports.md): the file that collects one chat's part of these logs.
- [Private session history](session-storage.md): who can read the chats themselves.
- [Tool routing](../agent-loop/tool-routing.md): the `tool_result` line written for each tool call.
