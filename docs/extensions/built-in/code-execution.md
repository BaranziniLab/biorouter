# Code Execution capability

> **What this is.** User guide to the built-in Code Execution capability, which backs Code Mode: instead of calling MCP tools one at a time, the model writes a short JavaScript program that batches many tool calls into a single execution.
> **Status:** Current. The capability is enabled by default, so no manual setup is normally needed.
> **Audience:** end users.

In Code Mode the model discovers which tools the enabled capabilities and loaded extensions expose, then writes JavaScript that BioRouter runs in one execution. Because intermediate results stay inside that script rather than round-tripping through the conversation, Code Mode is more context-efficient for a genuine multi-tool workflow.

> **Note.** This capability is **enabled by default**. Its internal registration still uses the legacy `PlatformExtensionDef` type; that storage name does not make it an installed extension. The configuration walkthrough below is only needed if you previously disabled it, or want to confirm its state.

## Configuration

1. Run the `configure` command:

   ```bash
   biorouter configure
   ```

2. Choose `Toggle Extensions`, then confirm `code_execution` is enabled:

   ```text
   ┌   biorouter-configure
   │
   ◇  What would you like to configure?
   │  Toggle Extensions
   │
   ◆  Enable capabilities and extensions: (use "space" to toggle and "enter" to submit)
   │  ● code_execution
   └  Extension settings updated successfully
   ```

## Available tools

| Tool | Description |
|------|-------------|
| `execute_code` | Run one JavaScript program that batches multiple MCP tool calls into a single execution. This is the capability's primary tool. |
| `search_modules` | Find a tool when the model does not know which module provides it. The result contains ready-to-use imports and signatures. |
| `read_module` | Read the tool definitions for a module the model already knows — `"serverName"` lists every tool with its signature, `"serverName/toolName"` gives full detail for one tool. |
| `wait_for` | Wait for a long-running job without a model request per check: Biorouter calls the job's status tool itself and returns one report when the wait stops, within a window of at most 270 seconds. |
| `watch_job` | Watch a long-running job and end the turn. Biorouter checks in the background, and the terminal outcome can trigger a continuation. For jobs that run for minutes to hours. Not offered in a chat hosted over ACP. |

## What Code Mode code looks like

Tools become importable functions grouped by capability or extension module. All calls are synchronous. A call returns a parsed object or array when the tool's result is a JSON object or array, and the result's text as a string otherwise, so a command that prints 120 returns `"120\n"`. A parsed result still reads as the tool's own text when the script turns it into a string, so `String(out)` and `JSON.parse(out)` work on either kind. What `shell` returns, failures included, is in [Developer](developer.md#what-shell-returns-in-a-script). `record_result(value)` is how a script returns a value to the conversation; it cannot show an undefined value, so a property read off a string (`out.stdout`) is left out. When that read off a tool's text, or when the result shows nothing at all, the script's result names the values that were undefined.

```javascript
import { text_editor } from "developer";
const content = text_editor({ path: "/path/to/source.md", command: "view" });
text_editor({ path: "/path/to/dest.md", command: "write", file_text: content });
record_result({ copied: true });
```

Several operations chain in one call rather than becoming three separate tool round-trips:

```javascript
import { shell, text_editor } from "developer";
const files = shell({ command: "ls -la" });
const readme = text_editor({ path: "./README.md", command: "view" });
const status = shell({ command: "git status" });
record_result({ files, readme, status });
```

The syntax rules are:

- Import with `import { tool1, tool2 } from "serverName";`
- Call with `toolName({ param1: value, param2: value })`
- Return with `record_result(value)`
- Use `` String.raw`...` `` when passing multiline shell, Ruby or PowerShell source as an argument, so backslash sequences such as `\n` survive intact rather than becoming real newlines in the JavaScript source.

`execute_code` also takes a `tool_graph` argument describing the execution flow for the UI. Each node names a `tool` (as `server/name`), a `description`, and the indices of the nodes it `depends_on`:

```json
[
  {"tool": "developer/shell", "description": "list files", "depends_on": []},
  {"tool": "developer/text_editor", "description": "read README.md", "depends_on": []},
  {"tool": "developer/text_editor", "description": "write output.txt", "depends_on": [0, 1]}
]
```

The graph is the model's own description, written before the script runs, and its labels can understate what a script does. What ran is recorded separately: each call the script made, with its tool and the arguments it was really given, is attached to the result for the interface and never sent to the model. The desktop shows it as Executed calls on the tool card.

### What the terminal shows

The line-oriented terminal (`biorouter run`, `biorouter session`) and the full-screen view list the same record when the script has finished, above its output:

```text
── 1 tool call execute_code ─────────────────────────
  1. developer/shell: list files

  executed calls (2)
    developer/shell  command: echo hello > /tmp/x.txt && uname -a
    developer/shell  failed  command: cat /nonexistent
```

- Each call is one line, its arguments cut at 200 characters. With `--debug` every argument is printed in full on its own lines and a failed call's error is added. With `--debug` the line-oriented terminal also prints the script's source under the graph before it runs, and there `/r` (full tool output) does what `--debug` does.
- A command built while the script runs (from a variable, a loop or another call's result) appears as it was run, not as the script spells it.
- Credential values are withheld with the same detector that screens tool output (`[REDACTED:api-token]`), even with `--debug`. Control characters are dropped, so an argument cannot recolour the terminal or hide part of a command. The call lines above the result get the same treatment: the full-screen view's argument lines and the graph's labels are the model's own words.
- The extension records at most 64 calls per script and cuts each call's arguments at 2 KB. It withholds credentials from the whole arguments before the cut, reading both the JSON text and each string inside it, so a credential the cut would split leaves no prefix in the record, on the desktop or in the terminal. Calls past that are counted (`5 additional calls not recorded`), and cut arguments are shown as recorded.

## What a script gets back

- **The whole output.** A script's call to `shell` returns everything the command printed, up to 400,000 characters, so a script can read a text file, change it and write it back. The last line always ends with a line break, whether or not the command printed one. Outside a script a long output is shortened for the conversation, with the full text saved to a file. Above the limit the call fails, says that the command has already run, and names the file that holds all of its output, so the command is not run twice.
- **Withheld credentials stay withheld.** The [secret guard](../../security/secret-guard.md) checks the whole output before the script sees it.
- **Whole numbers.** A number without a fraction reaches a tool as an integer, so `5` and `5.0` both arrive as `5`. A tool that asks for an integer accepts a value the script worked out.
- **A call that returns nothing.** A tool that answers with no content ran and returned nothing. The script receives a short line that says so, not an error.
- **The limits.** One script can make at most 256 tool calls and send 1 MiB in one call's arguments. Read large data in big pages and write each page as it arrives.

When a script stops on an error, its result still says what happened before that: the calls that finished, the beginning of what the tools that change something answered (such as the id of a job it started), and the value last passed to `record_result`. Answers of read-only tools are not quoted, because they can be read again. Quotes are cut at 300 bytes each and 3,000 bytes in all, and credentials are withheld from them.

A call that a guard refuses, such as the secret guard or an extension's file access rule, gives the script the guard's own reason, and the interface shows the same sentence on that call. The same holds for a call that this chat is not offered, and for one that needed your consent for Biorouter Copilot or the Biorouter Browser and did not get it. Other failures inside Biorouter keep their details out of the interface.

An error the script catches does not count against the script, so `execute_code` stays available. The loop guard counts it for the tool inside. When that tool fails the same way in script after script, Biorouter keeps refusing it, or its calls keep going without your approval, the model is warned from the third script on. After the sixth, later scripts cannot call that tool: the call is not run, and the script is told which of the three led to the stop, when it is on record. The tool is available again after a call that makes progress, or after your next message. A script in which the tool also worked does not count. The setting **Repeated failure detection** turns the guard off.

## Waiting on a job

Background shell commands, background tool calls and transfers return a structured `job_id` when they start and keep running. Use `code_execution__wait_for` or script `wait_for({ job_id })` to wait up to 270 seconds for that job. Named status tools remain available for other jobs. Daemon-backed chats can receive an automatic finish note for tracked jobs. Use `watch_job({ tool, arguments })` for jobs with an external status tool.

Inside a script, `sleep()` and `wait_for()` share a 270-second budget. A message you send to steer the turn ends the current wait and spends the remaining budget. Biorouter spaces repeated status checks and runs them through the usual permission and privacy checks. [Waiting on jobs](../../agent-loop/waiting-on-jobs.md)

> **Warning.** `execute_code` is annotated as destructive and non-idempotent, and it can reach every effective tool exposed by enabled capabilities and loaded extensions — including `developer`'s `shell` and `text_editor`. Every one of those calls is still decided on its own, under its own name; see [Permissions: every call a script makes is decided on its own](#permissions-every-call-a-script-makes-is-decided-on-its-own).

## Running calls in parallel

`parallel([[toolFunction, args], ...])` accepts up to 16 calls. It returns results in input order as `{ok: true, value}` or `{ok: false, error}`. Biorouter admits each call in order using its normal permission checks and counts each against the script's call limit. Consecutive tools marked read-only can run together. Other tools run alone in order. Stop cancels the batch.

Tools without an output schema can return a string or an object. A parsed result can also be used with common string methods such as `trim()` and `includes()` when the returned value has no field of that name.

## Permissions: every call a script makes is decided on its own

A script is judged twice, and neither judgement covers the other.

1. **The script itself** — `code_execution__execute_code` — is judged like any other tool call. In Manual Approval you are asked before a script runs, unless you have set `execute_code` to **Always allow**. Smart Approval asks too, because `execute_code` is annotated destructive. Completely Autonomous runs it, unless its text shows one of the operations that ask there, such as a write to a system folder. Then you are asked before any of the script runs, and **Deny** means none of it does. That includes text the script only writes to a file.
2. **Every tool call the script makes** — `developer__shell`, `developer__analyze`, `todo__todo_write`, and so on — is then decided exactly as the same call made directly would be, **under that tool's own name**: your [permission mode](../../security/permission-modes.md), your **Always allow** and **Never allow** entries for that tool, an administrator's [managed policy](../../security/managed-policy.md), the approvals that apply in every mode (sensitive system writes, global memory), and your PreToolUse and PermissionRequest [hooks](../../agent-loop/hooks/hooks-reference.md).

What that means in practice:

| Situation | What happens |
|---|---|
| Manual Approval, `execute_code` always allowed, and the script calls `developer__shell` | A card asks about `developer__shell` and shows the command — the same card, with the same **Allow once** / **Always allow** / **Deny** buttons, that calling the tool directly would raise. The script's step in the conversation shows it is waiting on that card. |
| The same, with `developer__shell` also always allowed | The shell call runs with no card. |
| `developer__shell` is set to **Never allow** | The call is refused with no card. The script receives a tool error, which it can catch and carry on from. |
| You click **Deny** on the card | The command does not run. The script receives *"The user has declined to run this tool."*, with the operation you declined, and the model is told not to do the same thing another way. A script that catches the error can go on to its other calls, and each of those is decided on its own. It may also not pass the answer on, and then the model does not know that you declined. |
| You click **Always allow** on the card | It is recorded for `developer__shell` — the tool the card named — not for `execute_code`. |
| Smart Approval | Each call is graded by that tool's own risk annotations. Read-only tools such as `chatrecall` run; everything else asks. A tool that carries no annotations asks, as it would directly — `developer`'s tools carry none. |
| Completely Autonomous | Calls run with no card, apart from the operations that ask in every mode. You are asked before the script runs when its text shows such an operation, and again when the script reaches the call. A command that is put together while the script runs is asked about only at the call. |
| A run with nobody to ask, such as a scheduled workflow | A call that would ask is refused at once, and the script is told why. |

Three consequences worth knowing:

- **In Manual Approval a script can ask more than once:** once to run at all, then once for each call it makes that your settings do not already allow. Clicking **Always allow** on a card for a tool the script uses in a loop stops the rest of the loop asking.
- **Always allow on `code_execution__execute_code` is yours to keep.** The script runs in a sandbox with no file, process or network access of its own; everything it does, it does through tool calls, and each of those is decided on its own. What that entry means is "do not ask me before running a script". It no longer also means "and allow everything the script calls". It is not a shipped default — a new `permission.yaml` is empty — so the entry exists only if you added it, by clicking **Always allow** on a script's card or in **Settings → Permissions**.
- **A refusal the script cannot see past stays a refusal.** A call that reads or changes the machine-wide memory store, reads the transcript database, or deletes a knowledge base is refused inside a script outright, as it always has been, rather than turned into a card.
- **A card does not say the call came from a script**, and that is a known limitation. It names the tool and shows the arguments, exactly as a direct call's card does; the script is visible only as the conversation step the card is waiting inside. So **Always allow** on such a card records a grant for that tool everywhere — direct calls included — from a card that did not tell you where this one came from. If that is more than you meant, use **Allow once**, or set the tool from **Settings → Permissions** where the scope is explicit.

A script you run yourself through the `POST /agent/call_tool` API is the one exception: that route is driven by a person rather than the model, bypasses the permission mode for the script too, and runs the script's calls as it always has.

## Tools that stay directly callable

While Code Mode is on, the model's direct tool list shrinks to this capability's own tools, and everything else is reached by importing it into a script. A few tools stay direct calls anyway:

- **Tools a script cannot reach.** These are the core `platform__*` operations and the workflow's structured-output tool, which the agent loop runs rather than any importable module, plus any tool the interface registered.
- **Tools a script must not run.** Deleting a knowledge base is shown to you for approval first, and a script call cannot raise that approval.
- **Delegation and workspace control.** The subagent tool and the `workspace__*` tools stay direct calls, because driving other conversations from inside a script is not what the sandbox is for.
- **The [Todo](todo.md) checklist tools.** All five stay direct calls, even though scripts can import them too. A checklist the model could only update by writing JavaScript was one it did not keep, and BioRouter's plan-first rule points a multi-step request at `todo_write` by name.
- **`developer__shell` and `developer__text_editor`.** The two everyday file and command tools stay direct calls by exact name, and stay in the script catalogue too, so a script can still import them from `"developer"`. A model reaches for them on nearly every task, and a script around one command cost a round of JavaScript for one call. Their job tools, `shell_status` and `shell_kill`, are reached from a script only (`DIRECT_FILE_AND_COMMAND_TOOLS`, `crates/biorouter/src/agents/reply_parts.rs:740`; tested by `shell_and_text_editor_stay_direct_and_importable_in_code_execution_mode`, `reply_parts.rs:3730`).

These are the cases people ask about; the full rule is one predicate, `survives_code_execution_filter` (`crates/biorouter/src/agents/reply_parts.rs:655`), which also keeps Biorouter Copilot's and the Biorouter Browser's tools, the Dictionary and global memory tools, the decision tools and A2UI's `present_surface` direct. The system prompt says which tools a section offers in one line per section: `Tools:` lists the direct ones, then the ones a script imports and from which module (`tools_line`, `crates/biorouter/src/prompts/system_tool_state.md:1`), and the prompt's header says once that the model calls or claims only the tools such a line lists (`system_tool_state.md:8`). A capability or extension known to have no tool this turn, and with no note saying why, is left out of the prompt altogether (`leave_out_empty_sections`, `crates/biorouter/src/agents/prompt_manager.rs:518`).

**One background option per tool.** When `code_execution__tool_job` is on the roster, a tool that may run in the background gets the host's `_biorouter_background` option ([Long-running tasks](../../agent-loop/long-running-tasks.md)). A tool whose own schema already declares a `background` parameter, such as `developer__shell`, keeps its own and gets no second one (`add_background_option`, `reply_parts.rs:920`; `declares_its_own_background`, `reply_parts.rs:963`; tested by `code_execution_roster_has_shell_direct_with_one_background_and_job_tools_in_scripts`, `reply_parts.rs:3769`).

## Example usage

In this example, BioRouter compiles a report that would otherwise take several separate tool calls.

### BioRouter prompt

```text
Create a LOG.md file with the current git branch, last 3 commits, and the version from package.json
```

### BioRouter output

> **Note.** In the transcript below the executed script is elided as `...`; see [What Code Mode code looks like](#what-code-mode-code-looks-like) above for the real syntax.

I'll help you create a LOG.md file with the git branch, last 3 commits, and version from package.json. Let me gather all this information in one operation.

`Execute Code code: import { shell, text_editor } from "developer" ...`

Let me check the package.json path first:

`Execute Code code: import { shell, text_editor } from "developer" ...`

Perfect! I've created the **LOG.md** file with:

- ✅ **Current git branch**
- ✅ **Last 3 commits** (with hash, message, author, and relative time)
- ✅ **Version** from ui/desktop/package.json

The file has been saved to the root directory as `LOG.md`.

## Related documentation

- [Waiting on jobs](../../agent-loop/waiting-on-jobs.md): `wait_for`, `watch_job`, `sleep()` and the pacing of repeated status checks.
- [Developer capability](developer.md) — the `shell` and `text_editor` tools most Code Mode scripts import, and the access controls that constrain them.
- [Todo capability](todo.md) — the checklist tools that stay directly callable in Code Mode, and the plan-first rules that use them.
- [Extension Manager capability](extension-manager.md) — the other lever for keeping the active tool count and context usage down.
- [Context engineering](../../agent-loop/context-engineering.md) — the broader picture of how BioRouter manages its context window.
- [Permission modes](../../security/permission-modes.md) — how to require approval before a script runs shell commands or edits files, and how a script's calls are decided.
- [Hooks reference](../../agent-loop/hooks/hooks-reference.md) — PreToolUse and PermissionRequest hooks, which judge a script's calls as they judge direct ones.
