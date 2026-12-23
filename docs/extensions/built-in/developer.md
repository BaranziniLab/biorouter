# Developer capability

> **What this is.** Two things in one file: a walkthrough of the built-in Developer capability (enabling it, a worked project-setup example, its six tools), and a reference on constraining it with permission modes, tool permissions and `.biorouterignore`.
> **Status:** Current. The capability and its `shell` / `shell_status` / `shell_kill` / `text_editor` / `analyze` / `image_processor` tools ship in `crates/biorouter-mcp/src/developer`, and the permission modes described match `crates/biorouter/src/security`. The shell kinds, the instructions text, what `shell` returns in a script and the rule for a chat without Biorouter Copilot, with the secret guard's refusal of desktop commands under it (wave 1e), match the code on 2026-12-18.
> **Audience:** end users, and anyone deciding how much autonomy to grant BioRouter.

The Developer capability lets BioRouter automate developer-centric tasks: editing files, running shell commands, and setting up projects. It also provides enhanced code editing and codebase analysis tools. It is enabled by default when BioRouter is installed.

Because `shell` and `text_editor` can run any command and modify any accessible file with your user privileges, this page carries the most substantive security guidance of any capability page. If you only want to know how to rein BioRouter in, skip to [Configuring access controls](#configuring-access-controls).

## Configuration

> **Note.** The Developer capability is already enabled by default when BioRouter is installed. The steps below are only needed to confirm or restore that state.

1. Run the `configure` command:

   ```bash
   biorouter configure
   ```

2. Choose `Toggle Extensions`, then confirm `developer` is enabled:

   ```text
   ┌   biorouter-configure
   │
   ◇  What would you like to configure?
   │  Toggle Extensions
   │
   ◆  Enable capabilities and extensions: (use "space" to toggle and "enter" to submit)
   │  ● developer
   └  Extension settings updated successfully
   ```

## Example usage

In this example, BioRouter sets up a Python bioinformatics analysis environment with pandas, scikit-learn, scanpy and python-dotenv, and initializes Git.

To follow along, either open a new session in BioRouter Desktop, or start one from a terminal:

```bash
biorouter session
```

> **Note.** This transcript was produced with Anthropic's Claude 4 Sonnet. Any tool-capable model can drive the capability; the exact wording will differ by model.

### BioRouter prompt

```text
set up a new Python bioinformatics project with pandas, scikit-learn, scanpy, and python-dotenv? Fetch the latest package versions, generate a README with those versions, and initialize Git
```

After about a minute, the whole analysis environment was set up.

### BioRouter output

```md
I'll help you set up a new Python bioinformatics project with those dependencies. I'll break this down into steps:

1. First, let's create a new directory and initialize the project
2. Then install the dependencies
3. Create a detailed README
4. Initialize git
5. Create some starter files
6. Let's begin:

[... shell commands, files created ...]

Great! I've set up a complete Python analysis project with pandas, scikit-learn, and scanpy integrations:

1. Created a new project directory and initialized a virtual environment
2. Installed pandas, scikit-learn, scanpy, and python-dotenv dependencies
3. set up the basic project structure with directories for:
    - config/
    - data/
    - notebooks/ 
    - pipelines/
4. Created essential files:
    - run_analysis.py (main analysis entry point)
    - .env (environment variables, e.g. data paths)
    - .gitignore (with common Python ignores)
5. Added a basic cohort loader with sample_id and diagnosis fields
6. Created an analysis module with two functions:
    - load_cohort (read and validate the cohort table)
    - run_qc (apply quality-control filters)
7. Added pipeline scripts under `pipelines/`
8. Updated requirements.txt with pinned versions
9. Created a comprehensive README.md with:
    - Installation steps
    - Project structure
    - Available scripts
    - Environment variables 
    - Latest package versions

The project structure is:

cohort-analysis/
├── config/         # Configuration files
├── data/           # Input datasets (gitignored)
├── notebooks/      # Exploratory analysis notebooks
│   └── eda.ipynb
├── pipelines/      # Analysis pipelines
│   └── qc_pipeline.py
├── .env            # Environment variables
├── .gitignore      # Git ignore file
├── run_analysis.py # Entry point
└── requirements.txt # Project dependencies

To start developing you can:

1. Run `pip install -r requirements.txt` to install dependencies
2. run the analysis with `python run_analysis.py` 

For example, to load a cohort and run quality control:

python run_analysis.py --cohort data/cohort.csv --step qc

Would you like me to add any additional features or make other improvements to the setup?
```

## Which shell runs a command

The `shell` tool runs every command in one shell, chosen once per process (`detected_shell`, `crates/biorouter-mcp/src/developer/shell.rs:152`):

| Where | The shell | How a command is passed |
| --- | --- | --- |
| macOS and Linux | the shell `SHELL` names, or `bash` when `SHELL` is unset or empty (`unix_shell`, `shell.rs:169`) | `<shell> -c <command>` |
| Windows | PowerShell 7 (`pwsh`) when it is on `PATH`, else Windows PowerShell 5.1 (`powershell`), else `cmd` (`detect_windows_shell`, `shell.rs:179`) | `-NoProfile -NonInteractive -Command <command>` for either PowerShell, `/c <command>` for cmd (`command_args`, `shell.rs:120`) |

The Developer instructions name that shell in one `shell:` line (`ShellKind::fact_line`, `shell.rs:96`). The line and the shell that runs come from the same detection (`ShellConfig::default`, `shell.rs:30`), so they cannot disagree:

| Kind (`ShellKind`, `shell.rs:47`) | The `shell:` line |
| --- | --- |
| A Unix shell named `sh`, `bash`, `zsh`, `dash`, `ksh` or `fish` (`POSIX_SHELLS`, `shell.rs:61`) | `shell: /bin/zsh; chain with '&&'`, with the path of the shell that runs |
| Any other Unix shell | `shell: /usr/bin/nu`, with no advice on chaining, because nothing has checked that shell's syntax |
| PowerShell 7 | `shell: PowerShell 7 (pwsh); chain with '&&' or ';'` |
| Windows PowerShell 5.1 | `shell: Windows PowerShell 5.1 (powershell.exe); chain with ';' or 'if ($?) { ... }', not '&&'` |
| cmd | `shell: cmd.exe; chain with '&&'` |

The rest of the shell guidance follows the same kind (`shell_guidance`, `crates/biorouter-mcp/src/developer/rmcp_developer.rs:377`):

- **A Unix shell:** find files and code with `rg`, and run a virtual environment's programs by path, as `venv/bin/python`.
- **PowerShell, either version:** prefer `rg`, else `Get-ChildItem -Recurse -Filter` and `Select-String`; run `./venv/Scripts/python`; write paths with forward slashes, so a sequence such as `\n` in a path is not read as a newline. A virtual environment is used by path because the default execution policy of a Windows client refuses `Activate.ps1`.
- **cmd:** prefer `rg`, else `dir /s /b` and `findstr`; run `venv\Scripts\python`; write paths with backslashes, because cmd's own commands read `/` as an option.

No guidance names `&&`: how to chain commands is the `shell:` line's alone (`shell_guidance_names_each_kind_and_its_chaining`, `rmcp_developer.rs:4432`; `the_shell_tool_description_does_not_hard_code_and_and`, `rmcp_developer.rs:4732`). The opening on Windows has no Unix command list and no advice to read a file with `text_editor` rather than `cat` (`base_instructions`, `rmcp_developer.rs:310`).

### What the instructions say, once

The Developer instructions are the opening (what the capability is for and which tool does what, then the operating system, the working directory, the `shell:` line and whether this is a container), the version control block, the `text_editor` notes and the shell section (`get_info`, `rmcp_developer.rs:1172`). Each thing is said in one place (`the_developer_text_says_each_thing_once`, `rmcp_developer.rs:4662`):

- What a call returns, the foreground budget and background jobs are in the `shell` and `shell_status` tool descriptions, which go out with the tools on every operating system, and nowhere in the instructions (`background_advice_lives_in_the_tool_descriptions_only`, `rmcp_developer.rs:4595`).
- The shell section holds only what no other text says: each command runs in its own process, so a directory change does not carry to the next call; the `Accept: text/markdown` hint for fetching web pages; and the guidance for the kind of shell (`shell_tool_instructions`, `rmcp_developer.rs:360`).
- Inside a git repository the version control block names the branch and how many changes are uncommitted, and forbids history-rewriting or destructive git commands unless the person asks for them (`git_context_block`, `rmcp_developer.rs:270`). It says nothing about committing: the system prompt's rule, commit or push only when the person asks, is the one rule (`no_commit_mandate_in_the_git_block`, `rmcp_developer.rs:4761`). A chat waits at most two seconds for `git` when it starts, and no other chat waits for it; a slower `git` leaves the block out (`GIT_CONTEXT_LIMIT`, `crates/biorouter-mcp/tests/developer_slow_programs.rs`).

Under a composed prompt the guidance is narrowed to the Developer tools on the chat's roster, so a roster of `shell` alone is not told to wait with `shell_status` (`narrow_developer_guidance`, `crates/biorouter/src/agents/prompt_manager.rs:499`).

### In Code Execution mode

With [Code Execution](code-execution.md) on, the default, `shell` and `text_editor` stay on the model's direct list and are also importable in a script; `shell_status` and `shell_kill` are reached from a script only (`DIRECT_FILE_AND_COMMAND_TOOLS`, `crates/biorouter/src/agents/reply_parts.rs:721`). `shell` keeps its own `background` parameter and is not given the host's second background option, because a tool whose schema already declares `background` runs itself in the background (`declares_its_own_background`, `reply_parts.rs:941`; tested by `a_tool_with_its_own_background_parameter_gets_no_second_one`, `reply_parts.rs:1030`).

#### What `shell` returns in a script

Inside a `code_execution__execute_code` script, `shell({ command })` hands the script everything the command printed, without the shorter copy kept for the person, so `echo 40` reads `"40\n"` (`assistant_tool_result_text`, `crates/biorouter/src/agents/code_execution_extension.rs:3917`):

| The command | What the script gets |
| --- | --- |
| Succeeds | Its output as a string. A printed number, `true` or quoted word is text too: a command that prints 120 returns `"120\n"`, so `.trim()` and `Number(out)` work as on any output (`a_tool_result_is_a_parsed_object_or_array_and_otherwise_its_text`, `code_execution_extension.rs:10046`). Output that a direct call would shorten, over 100 lines or 40,000 characters, still reaches the script whole; the person sees its first and last lines (`process_shell_output`, `crates/biorouter-mcp/src/developer/rmcp_developer.rs:3037`). |
| Succeeds and prints one JSON object or array | The parsed value, so `out.name`, `out[0]`, `Array.isArray(out)` and `out.map(...)` work. Turned into a string, by `String(out)`, `` `${out}` ``, `"" + out` or `JSON.parse(out)` (which converts its argument first), it reads as the command's own text (`parse_result_to_js` and `reads_as_its_text`, `code_execution_extension.rs:2232` and `:2266`). Recorded with `record_result`, walked with `for...in` or passed to the next call, it is exactly the JSON. Only the top-level value reads as text; a nested object is an ordinary one. |
| Exits non-zero or is ended by a signal | The call throws `Tool error from developer__shell: ` followed by the output and its `[shell: command exited with status N]` or `[shell: command terminated by a signal]` line (`rmcp_developer.rs:2071`; `completed_sub_call_outcome`, `code_execution_extension.rs:4561`). A `try` and `catch` in the script catches it. |
| Is refused, or prints more than 400,000 characters | The call throws, naming `developer__shell` and the reason: `Dispatch error from` for a refusal before the tool runs, such as the secret guard's, and `Tool error from` for the tool's own, such as the foreground `sleep` rule or the output limit. Over that limit the error says that the command has already run and names the file that holds all of its output (`code_execution_extension.rs:4941` and `:4923`). |

With `background: true`, a job that keeps running returns a structured `{job_id, kind, log_path}` to the script. A job that ends within two seconds reports its outcome immediately. An early failure throws like a foreground failure.

Before 2026-12-18 a parsed result turned into a string read `[object Object],[object Object]`, so a model that ran `JSON.parse(out)` on a command's printed JSON list failed three times in one run with "expected value at line 1 column 2". `a_parsed_result_turned_into_a_string_is_the_tools_own_text` (`code_execution_extension.rs:10126`) runs those idioms on a printed list, then checks that an object result recorded, walked or passed on is unchanged.

## Foreground and background commands

The `shell` tool runs a command one of two ways, and the difference matters more than it looks.

**Foreground** is the default: the command blocks the turn until it finishes, and its output comes back as the tool result. It carries a wall-clock budget, 240 seconds by default. When the budget expires BioRouter kills the command's **whole process group** — not just the shell it launched — and the call fails with an error that names the command, how long it ran, and what to do instead, followed by what the command printed before the kill (a bounded preview of its first and last lines). Nothing is left running. The error is marked not retryable, because the same command would be killed again at the same point, so keep each foreground command, any `sleep` included, well under the budget. The tool description says so too: under about 200 seconds at the default budget.

A foreground command that opens with a plain `sleep N` the shell waits for (`sleep 240`, `sleep 240; tail log`, `sleep 4m && ls`), where `N` is at least the budget, is refused before it runs, with an `INVALID_PARAMS` error that starts with "Not run" and suggests a shorter poll or `background=true`. It would only have spent the whole budget to be killed inside the sleep. Only that shape is read: `sleep 300 &`, `cd x && sleep 300`, `sleep $DELAY`, a pipe or a redirection run as before, and a `background=true` call has no foreground budget to refuse by.

A foreground command is finished when its shell exits. If the shell started something in the background with `&` that still holds the command's output (`cd dir && nohup job > log 2>&1 &` under bash, or `nohup job &` under any shell), the call waits two seconds for the output to close and then returns what was printed, with a note saying so. The process it started keeps running. Anything it prints to that output is discarded, and the output is closed 30 seconds after the shell exited, which can stop a process that writes to it later. Start long work with `background=true`, or send its output to a file and read the file.

**Background** is `background=true`. The call returns a `job_id` and the job keeps running across tool calls, watched or peeked at with `shell_status` (omit `job_id` to list every job; give `job_id` for one job's status and the output since the last look; add `timeout_secs` to block until it exits), and stopped with `shell_kill`. There is no budget. This is where a dev server, a build, a test suite or a long training run belongs.

Use `code_execution__wait_for` with the returned `job_id` to wait in the current turn. Daemon-backed user chats can receive an automatic finish note. [Waiting on jobs](../../agent-loop/waiting-on-jobs.md)

Each running job is also recorded in `<data>/developer/run` (`BIOROUTER_DEVELOPER_RUN_DIR` when set; under `BIOROUTER_PATH_ROOT`, `<root>/data/developer/run`), so the next Developer capability to start, in any Biorouter process, stops the jobs a crashed process left running, once it has confirmed each is still the process that was started (`run_dir`, `crates/biorouter-mcp/src/developer/background.rs:1532`). The jobs of a Biorouter process that is still running are left alone.

### Reading a background job

A background job can be followed with the shell alone, because a roster may grant `shell` without `shell_status` (issue #538):

- **The start reply waits up to 2 seconds.** A job that ends in that time is reported like a foreground command: its status, its output, and for a non-zero exit or a signal the `[shell: command exited with status N]` line, an error result and a `tool_failure` envelope. A job still running gets "Started background job job-N." as the first sentence, followed by its label and log path. The wait is the cost of reporting an instant failure; every start of a job that keeps running takes 2 seconds longer.
- **Every job writes a log file.** It lives in the temp directory, readable only by you (mode 0600 on macOS and Linux), with a name no other job or chat shares, and the reply names it with a command that reads its end, written for the shell that runs the job (`read_log_command`, `crates/biorouter-mcp/src/developer/background.rs:550`): `tail -n 50 <path>` on a Unix shell, `Get-Content -Tail 50 '<path>'` under PowerShell, and `type "<path>"` under cmd, which has no tail and so prints the whole log. The file holds the job's raw output from both stdout and stderr. Once the operating system reports how the job ended, Biorouter appends one last line such as `[biorouter: background job job-1 exited with status 0]`. A line the job printed itself never ends the job or changes its status. A log stops at 16 MiB, and all logs in one Biorouter process together stop at 256 MiB; a log that stops says so, and still gets its last line. The file is removed when the chat's Developer capability shuts down, or, for a job still running then, when that job finishes. A crash can leave files behind in the temp directory, as it can for long foreground output.
- **`shell_status` returns what a terminal would show** (issue #528). A line a progress bar rewrote with carriage returns comes back as its final state, an unfinished line is shown up to its last whole character and is not repeated while it stays the same, and one result is at most 100 lines and 8,000 characters. Longer output comes back as its first and last lines, with the path of a private file that holds the raw text the result covered. Each job keeps its four most recent such files.
- **A job whose shell will not exit gets an advisory** (issue #523). In a pipeline the shell waits for every stage, so a process the job started that outlives its parent and holds a stage's input open keeps the job running. When a check of a running job finds no new output, `shell_status` reads the process table once (bounded to one second) and names any member of the job's own process group whose parent left the job. The job stays `running`, with no exit status, because none exists yet; nothing is signalled. `shell_kill` stops the job's own process group.

The budget exists because a foreground command that turns out to be far more expensive than it looked — a `find` over a whole home directory, a query with no index — blocks the turn for minutes with nothing to show for it. Two things make that visible while it happens:

- The tool card in chat reports the elapsed time every 15 seconds ("shell: still running after 45s — …"), so a silent command is distinguishable from a stuck agent.
- The command is listed in the active-work view (`GET /active_work`) for as long as it runs, alongside background jobs, subagents and scheduled runs, and `POST /active_work/{id}/cancel` stops it on its own without ending the turn. The row names the chat that ran the command, as a background job's row does. The view shows it only to a caller that could open that chat, and only such a caller can stop it; see [Reaching a private chat from a script](../../deployment/programmatic-session-access.md).

Set a foreground call’s budget with `timeout_secs` (an integer from 1 to 270). Without it, configure the budget with [`BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS`](../../configuration/environment-variables.md#foreground-shell-budget) (seconds; `0` disables it).

> **Stop reaps the whole tree.** Pressing Stop, cancelling the turn, or hitting the budget terminates the command's process group, so anything the command itself spawned goes with it. This holds for a command the model runs directly and for one it runs from inside a [Code Execution](code-execution.md) script.

## Calling a chat's tools from its shell

In a chat served by a local Biorouter daemon, a foreground shell command can use
[`biorouter tool`](../../cli/command-reference.md#tool-list--show--call) to call
tools available to that chat. Use `biorouter tool list` to see the exact names,
`biorouter tool show NAME` for the input schema, and `biorouter tool call NAME`
to invoke a tool. Pass a JSON object with `--args`, `--args-file`, or stdin.

The list can include knowledge, Web & Documents, Chat Recall, and enabled
extension tools. The chat's tool policy and privacy limits apply. Call a tool
directly in the chat if it needs approval, folder access, or an answer. Shell
calls run one at a time with a 270-second budget within the foreground
command's lifetime. Background jobs and daemons bound to a non-loopback
address offer no shell tool access.

The shell command's output is part of the chat. Individual calls have no
separate transcript or usage entry, and the chat's repeated-call limit does
not apply. Another program on the same computer with debugger access to the
shell process can use its tool access for as long as the foreground command
is active.

## Configuring access controls

By default, BioRouter can run system commands with your user privileges and edit any accessible file **without your approval**. This is because BioRouter runs in Autonomous permission mode by default and has access to the Developer capability's shell and file editing tools. While this configuration lets BioRouter work quickly and independently, there is potential for unexpected outcomes. Understanding the available access control features helps you configure BioRouter to match your comfort level and specific needs.

> **Tip.** See the [Quick setup example](#quick-setup-example) below for ways to configure more control over BioRouter's behavior.

### Developer capability tools

The Developer capability provides these tools:

| Tool | Description | Use Cases | Risk Level |
|------|-------------|-----------|------------|
| `shell` | Execute shell commands | Running tests, installing packages, git operations | ⚠️ High<br />Can run any system command with your user privileges |
| `shell_status` | Inspect a running shell job | Check progress and collect output | Read-only job status |
| `shell_kill` | Stop a shell job | Cancel work started by the shell tool | Terminates the selected job |
| `text_editor` | Read, write, and edit files | Code refactoring, creating files, updating configs | ⚠️ High<br />Can modify any accessible file |
| `analyze` | Analyze code structure | Understanding codebase, finding dependencies | ✅ Low<br />Read-only code analysis |
| `image_processor` | Process and resize images | Optimizing assets, format conversion | ✅ Low<br />Image manipulation only |

Desktop observation and control belong exclusively to [Biorouter Copilot](computer-controller.md),
which obtains a separate grant for each user request. Developer does not supply a desktop
screenshot tool or an alternate native-control route.

Where Copilot has no tool on a chat's list (switched off, waiting for its macOS grants, or unable
to work on this computer), the system prompt tells the model never to capture or read the screen,
windows or apps, or send them clicks or keys, through the shell or a script, and, if no listed
tool does it, to say so and tell the person how to do it themselves
([The shell rule without Copilot](computer-controller.md#the-shell-rule-without-copilot)).

In every chat, whether or not Copilot is offered, `shell` also refuses such a command before it
runs, in the foreground and as a background job: the secret guard reads a command, the code an
interpreter is given and the script files it runs, and refuses one that captures the screen,
reads which app or window is in front or lists other apps' windows, or fakes clicks or key
presses (`Reason::Desktop`, `crates/biorouter-mcp/src/secret_guard/resolve.rs:192`; checked at
`crates/biorouter-mcp/src/developer/rmcp_developer.rs:1949`). The refusal names no capability and
tells the model to tell the person, who can run the command in a terminal. Opening a file or an
app, notifications, the clipboard, and installing, finding or testing these tools stay allowed
([Screen, front app and fake input](../../security/secret-guard.md#screen-front-app-and-fake-input)).
A shell may not start Copilot's own engine either (`Reason::CopilotEngine`, `resolve.rs:171`).

### Access control features

You can layer multiple controls to match your risk tolerance and workflow.

**[Permission modes](../../security/permission-modes.md)** control when BioRouter asks for approval:

| Mode | Description | Use Cases |
|------|-------------|-----------|
| Autonomous<br />CLI: `auto` | Ordinary tool calls run automatically. Sensitive actions can still require approval. | Best for experienced users in safe environments |
| Manual Approval<br />CLI: `approve` | Review every action | Recommended for sensitive work or when you want maximum control |
| Smart Approval<br />CLI: `smart_approve` | AI decides what needs review | Balanced approach |
| Chat Only<br />CLI: `chat` | Disable all tools | For maximum security and models that don't support tool-calling |

**Tool permissions** let you set `Always allow`, `Ask before`, and `Never allow` permissions for individual capability or extension tools when in Manual Approval or Smart Approval modes.

**`.biorouterignore` files** restrict which files and directories BioRouter can access (`.gitignore` files are the fallback).

> **Tip.** You can change permission modes during a session without restarting. In the CLI, use the `/mode` command (for example `/mode approve`). In Desktop, use the mode selector button in the bottom menu.

#### Quick setup example

You might want more control over BioRouter's operations when working with sensitive systems, exploring unfamiliar codebases, using untrusted models, or simply preferring to review actions before execution.

Here's an example configuration that enables oversight:

1. **Set the [permission mode](../../security/permission-modes.md)** to Smart Approval or Manual Approval:

   ```yaml
   # ~/.config/biorouter/config.yaml
   BIOROUTER_MODE: smart_approve  # or approve
   ```

2. **Create a `.biorouterignore` file** in your project to protect sensitive files:

   ```text
   .env*
   secrets.*
   *.key
   *.pem
   .git/
   ```

3. **Configure tool permissions** based on your needs.

As you become more comfortable with BioRouter's behavior, you can adjust these settings to reduce friction while maintaining appropriate safeguards for your environment.

## Related documentation

- [Security guide](../../security/README.md) — the umbrella page for using BioRouter safely.
- [Permission modes](../../security/permission-modes.md) — the full reference for approval modes and per-tool permissions.
- [Biorouter Copilot capability](computer-controller.md) — the other high-privilege built-in capability; it automates your desktop rather than your project, and the same access controls apply.
- [Code Execution capability](code-execution.md) — Code Mode scripts import `shell` and `text_editor` from this capability, so they inherit its blast radius.
- [Configuration file reference](../../configuration/config-file-reference.md) — where `BIOROUTER_MODE` and other settings live in `config.yaml`.
