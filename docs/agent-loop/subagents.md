# Subagents

> **What this is.** A guide to subagents — the temporary biorouter instances the main agent spawns to run a task in isolation — covering how to invoke them in natural language, configure them with a workflow file, control their extensions, how their answers come back, and what they are forbidden to do.
> **Status:** Current.
> **Audience:** end users

Subagents are independent instances that execute tasks while keeping your main conversation clean and focused. They bring process isolation and context preservation by offloading work to separate instances. Think of them as temporary assistants that handle specific jobs without cluttering your chat with tool execution details.

> **Note.** A *subagent* is not a *subworkflow*. A subagent is a temporary instance the main agent spawns during a chat session, configured either by your natural-language request or by naming a workflow file. A [subworkflow](../workflows/subworkflows.md) is a workflow file registered in another workflow's `sub_workflows` field, which the parent workflow exposes as a tool. Subagents are driven from a conversation; subworkflows are driven from a workflow definition.

## How to use subagents

> **Note.** biorouter can autonomously decide to use subagents when it determines they would be beneficial for your task - you don't always need to explicitly request them. This happens automatically in autonomous [permission mode](../security/permission-modes.md) (the default). Subagents are disabled in manual approval, smart approval, and chat-only modes.

To use subagents, ask biorouter to delegate tasks using natural language. biorouter automatically decides when to spawn subagents and handles their lifecycle. You can:

1. **Request specialized help**: "Use a code reviewer to analyze this function for security issues"
2. **Reference specific workflows**: "Use the 'security-auditor' workflow to scan this endpoint"
3. **Run parallel tasks**: "Create three HTML templates simultaneously"
4. **Delegate complex work**: "Research quantum computing developments and summarize findings"
5. **Control extension access**: "Create a subagent with only the developer extension to refactor the code"

You can run multiple subagents sequentially or in parallel, and no command is needed. For a large task, type `/multiplex` and the task, or ask for Multiplex: the agent then works in stages, with one subagent per piece and a check of the results. [Multiplex](multiplex.md) describes it, and [the playbook](multiplex-playbook.md) how to cut a task into good pieces.

| Type | Description | Example phrasing | Example request |
|------|-------------|------------------|---------|
| **Sequential** (Default) | Tasks execute one after another | "first...then", "after" | `"First analyze the code, then generate documentation"` |
| **Parallel** | Tasks execute simultaneously | "parallel", "simultaneously", "at the same time", "concurrently" | `"Create three HTML templates in parallel"` |

> **Note.** A subagent that fails does not go missing. Once all of them have ended, the agent gets one count that names each one and how it ended, for example answered, incomplete, error or stopped ([every ending](multiplex.md#how-a-run-can-end)). A subagent that a limit stopped reads as incomplete and keeps its last words. The agent is asked to start an unfinished piece again once, and to report it as not done if it fails again in the same turn without getting further.

## Watching a subagent work

Subagents used to be opaque: you saw a spinner, then a summary. Now every subagent is an ordinary chat you can follow, open, talk to and stop: the same conversation the parent agent is delegating to.

### Subagents run in the background

A subagent runs in the background and **opens no tab** unless someone asks for one. The chat that started it lists it in its **chat summary**, the side panel to the right of the conversation (or the popover from the summary button in the chat header when the window is too narrow for the panel), in its **Agents** section, or under its phase in the **Plan** section when the chat has a phase plan. Each subagent is one small mark:

- **its shape** says what kind of model does the work: a square for a language model, a circle for a decision model (the circle is also every phase gate and every monitor in the Decisions section);
- **its fill** says where it stands, so you never need the colour: hollow (waiting to start), hollow with a core (running, or stopping), half full (it needs an answer, it was stopped before it finished, `incomplete` in records, it was interrupted when the app or daemon stopped, or it has gone quiet), solid (completed), a cross (failed);
- **its colour** says the same again: blue while it runs, amber when it waits for you or has gone quiet, red when it failed, a calm green when it finished.

With four subagents or fewer, each is a row led by its mark: its role (the short label the parent gave it, or its name when it has none) and how long it has run, then the model and **one line of what it is doing**: "Working…" while it runs, its result line once it ended, or **"Quiet for 4m"** when a running subagent has recorded no activity for a while. Quiet is a hint that it may be waiting on something slow, not a verdict that it has stopped. With more, the marks form a grid, one square per subagent in the order they started, with the five that most need a look listed under it (waiting for you, failed, running, then the newest) and **Show N more** for the rest; from 100 subagents the squares get smaller. A phase with a single subagent shows its row alone, without a grid above it.

Everything else is in the subagent's **card**. Hover over a square or a row and the card appears beside it: its name, its model and where it runs (and, for a decision model, that it is one), which of the chat's monitors also watch it, the task, the result and how long it ran, and under Details the extensions, skills and knowledge bases it was given (by name) and what it used. Click and the card stays open, so you can use **Open in a tab**, which opens that subagent as a tab. A click never opens the tab by itself. This is the app's one rule for the pointer: hover peeks, click pins.

Two things open a tab when the subagent starts, instead of leaving it in the background:

- **You ask for one.** Ask the agent to let you watch a subagent in its own tab, and it passes a `placement` (`tab`, `split` or `window`) on the spawn.
- Choose **Settings → Chats → Open tabs automatically → Always** to request a background tab for each new subagent (`BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS`, off by default).

Two things suppress a tab whatever was asked: no desktop window attached (a terminal session or a bare daemon), and the **Never** choice for **Open tabs automatically** described in the [Workspace Control guide](../extensions/built-in/workspace.md#focus-etiquette). A subagent still runs in either case, and the parent agent is told when a tab it asked for did not open, so it does not tell you one did.

A background subagent still carries its `subagent` badge, so when you open it from the side panel or from History, its tab shows which chat it belongs to.

### How the answers come back

The agent starts its subagents and ends its reply. The turn stays open: it shows "Waiting for 1 subagent this chat started ('…'). Its result is added here when ready; Stop stops it.", adds each answer to the chat when it is ready, and adds one count after the last. Then the agent goes on with the answers in front of it, so its final answer uses them. Waiting costs no model call.

- **Nobody has to be at the keyboard.** A scheduled or command line run also ends with its answer.
- **A message you send while the turn waits** ends the wait and is answered in the same turn. The agent first sees a count of what has come so far, if anything has. The other answers are added when it ends its reply again. The terminal chat keeps the message until the turn ends.
- **Stop** ends the wait and stops the subagents. What they left stays in their own chats.
- **A structured final output** that the model wrote before the answers were in is not shown, because it was written without them. The one it writes after is the turn's answer.
- **A long answer** is shortened, and it ends with the call that returns it whole. Each answer may take about 15,000 bytes, and less when the answers of a stage would not fit together in the model's window.
- **When a limit ends the turn itself**, such as the action limit, the turn still collects what its subagents return, but there is no further reply that uses it. Send a message to go on.

### The subagent tab

When a subagent's tab opens (from the side panel, from History, or at spawn when a tab was asked for), it opens **in the background** (it never steals the composer you are typing into) and carries a `subagent` badge. The tab is titled by the subagent's role, with "{role}: {task}" as its tooltip; a subagent with no role is titled by its task. At the top of its transcript, one line shows:

- **Subagent of** and the parent chat's name: a link back to the chat that delegated the work. The parent's id is not shown; the tab's context menu has **Copy chat ID**;
- **What it can use**: an InfoTip naming the extensions and knowledge bases it was given, at most three of each, then "and N more";
- **Instructions**: the exact instructions and system prompt the child was started with, closed by default, in the app's ordinary text. This is their one place: the transcript no longer repeats them as its first message, although the saved chat and its exports keep it;
- **Stop**: the kill switch.

Below that line is the child's live transcript, streaming its tool calls as they happen. A tab that cannot send (in a browser, for instance) offers no edit pencil on your messages, because an edit there could not be saved; Copy stays.

### Watch, steer, stop

Three things you can do from that tab:

- **Watch.** Read the transcript as it streams. You are not interrupting anything.
- **Steer.** Type into the tab's ordinary composer. While the child's turn is running, the composer works as in any running chat: Enter queues your message for when the turn ends, and Cmd+Enter (Ctrl+Enter on Windows and Linux), or **Add now** on a queued message, injects it into the running turn as a mid-turn correction ("stop at step 3 and summarise"). Between turns Enter starts a new turn. Either way it is labelled in the transcript as a **direct user message**, permanently.
- **Stop.** The line's Stop control ends the child's run. If the chat that started it is waiting, it gets what the child had produced, marked `incomplete`, and its count lists the child as stopped. The agent does not start a stopped subagent again unless you ask for it. A child that had finished before you pressed Stop stays `completed`.

> **Watch is the only one of the three in a browser.** On a page served by `biorouter serve` the tab has no composer and no Stop: steering and stopping a subagent need proof that a person acted, which only the desktop application holds. The tab says so in place of both controls rather than refusing on click — see [Browser access](../deployment/browser-access.md#what-a-browser-can-and-cannot-do).

**Closing the tab never kills the child.** That is the same rule as every other tab in BioRouter: closing is a view operation. Stop is the only kill switch, and a child whose tab you closed is still reachable from History.

If you typed into the tab, the parent is told. Its tool result carries `human_intervened` and gains a line — *"Note: the user intervened directly in this subagent's tab during the run."* — so it weighs the child's self-report accordingly instead of assuming an untouched run. Nothing is said when you did not: silence there would read as a claim that someone checked.

The flag tracks **messages you sent**, so it is Steer that sets it, not Stop. Pressing Stop without typing cancels the run without marking the result as intervened.

### Monitors on a subagent

A subagent can be watched by decision-model monitors like any chat, and they can come from the chat that started it as well as from its own tab:

- **Yours, on the parent.** Tick "Also watch the subagents this chat starts" on a monitor of the parent chat (`--subagents` with `biorouter session monitors`), and every subagent it starts gets a copy. Saving the parent's monitors again updates the copies on the subagents still running.
- **The agent's.** The parent agent can give a subagent monitors when it spawns it (the `subagent` tool's `monitors` field, offered only in a chat that has a decision model it may use), through a phase of its plan, or later with `workspace_monitor` (which also reaches the parent's own chat when `session_id` is left out). They are yes/no questions that stop or steer the subagent, at most 4 per subagent within the chat's 8. The agent may change or remove only the monitors it set, never yours.
- **Yours, on the subagent.** Open its tab and use its Monitors dialog, or `biorouter session monitors <subagent id>`. You may change or remove any of its monitors, the agent's included; in the app, editing one of the agent's makes it yours.
- **A sub-workflow's.** A subagent spawned from a sub-workflow that declares `decision_settings` starts with its monitors, as yours.

A subagent's chat runs its `turn_end` monitors at the end of each of its turns, and a `turn_end` steer sends it back to work. Every monitor is checked against the parent chat's privacy tier when the subagent is spawned, so a private chat's subagent is never started with a hosted decision model. The full rules are in [Monitors on subagents](decision-models.md#monitors-on-subagents).

**When a monitor stops a subagent,** its result reads `incomplete` and opens with which monitor stopped it and why, as in "Stopped by monitor 'Off task' (set by this chat's agent): P 0.93 reached its threshold 0.80. Its question: "Is the agent editing files outside src/?". The run did not finish." That sentence is the first line the side panel, `biorouter session subagents` and the terminal pane show for it. The parent agent is told it was stopped and did not finish. After its own monitor's stop it may read the subagent, continue it or change the monitor; after yours it is told to tell you and wait, not to work around it. A copy of one of your "also watch" monitors that stops one subagent also stops its siblings and the chat that started them.

### When the chat that started it stops

Stopping a chat stops its subagents. A plain Stop in the chat that started them (the Stop button, `biorouter session cancel`, Ctrl-C in the terminal) and a decision-model monitor's stop of that chat both stop every subagent it started that still has work in flight: a delegated run that is running or queued, a later turn in its tab, or a Stop-and-Send continuation waiting to start. Finished subagents are left alone. Each stopped subagent ends `incomplete`, keeps what it had done, and its result and its own tab say why:

- "Stopped because the person stopped the chat that started this subagent."
- "Stopped because monitor 'Form reached' stopped the chat that started this subagent."
- "Stopped because monitor 'Form reached', set by the person to watch every subagent of that chat, stopped subagent 'Fetch the data'."

A sentence names a subagent by its role when it has one ('data loader'), as the side panel does, and by its task only when it has no role.

Stop-and-Send in the parent (sending a correction while its turn runs) leaves the subagents running, because the next turn collects their answers, and so does cancelling a tool approval. After a monitor's stop, the parent's turn waits up to 30 seconds (`BIOROUTER_MONITOR_STOP_SETTLE_SECS`) for the subagents to stop, so it can collect what each had done, and names any that had not stopped by then. See [A stop stops the chat's subagents](decision-models.md#a-stop-stops-the-chats-subagents).

### When the child needs your permission

Even in Completely Autonomous mode some operations always ask — a recursive delete of a directory the session did not create, a write into a credential store, anything the security floor stops. A subagent running one of those has to reach **you**, and a card that lives only in a conversation you are not looking at is the same thing as no card at all.

So the ask appears in **two** places: the child's own tab, and the conversation *you* started — the top of the chain, if the work was delegated more than once, because every layer below it is itself an agent. It is one decision with one identity: answer it in either place and the child continues. That matters most where the child has no tab to answer in: a background subagent (the default), a child past the four-tab fan-out cap, a fan-out you never opened.

Two things it is not:

- **The parent agent is not asked.** The card is shown to a person, in the chat a person is watching; the delegating model never sees it and cannot answer it. An approval a security inspector raised may only ever be answered by a person, at any depth.
- **It is not a record.** An approval card exists only while somebody has to answer it, so it is never written into the delegating conversation's history — answered or expired, it leaves nothing behind in a chat it was never part of.

If nobody answers, nothing is quietly allowed: the call is refused, the child is told the approval expired, and it carries on without it.

A subagent that runs on Claude Code or Codex is the one exception for now: its tool calls reach Biorouter through its bridge, which shows the card in the subagent's own tab only. Open the subagent from the side panel to answer it.

**Folder access works the same way.** When a subagent's file operation needs a folder outside its working folder, its folder card is shown in its own tab and in the chat you are watching, as one decision. Until 2026-11-10 that card waited only in the child's own session, so a background subagent's request sat unseen until it expired. A denial ends the child's call with "Folder authorization required for <folder>. … Access was not approved." and an unanswered card with "… The request expired before anyone answered it, so access was not given."

A **direct** subagent may also use the folders you allowed with **Allow for this session** in the chat that started it, when both are at the same privacy tier. They are the same grants, so revoking one in the parent ends it for the subagent too. A grandchild does not inherit them, a grant you give in a subagent's own card stays on that subagent, and an "Allow once" never carries over. The inherited folders are not listed in the subagent's own working-folder card. See [External folder access](../security/folder-access.md#subagents).

### The fan-out cap

When subagents do open tabs at spawn (you asked, or the setting is on), at most **4** children *running at the same time* get a tab from one parent. Ask for ten subagents in parallel with the setting on and you get four tabs, not a tab storm; children five through ten run in the background, appear in the side panel and in History nested under their parent, and can be read with `workspace_read_conversation`. A spawn is **never refused** because of this cap, and the parent is told which children did not get a tab so it does not claim one exists. Raise or lower it with `BIOROUTER_WORKSPACE_MAX_VISIBLE_CHILD_TABS`.

It is a cap on the burst, not a running total of open tabs. Each slot is released when that child's run ends, so a parent that spawns four, waits for them, and spawns four more gets tabs for all eight. Tabs you open yourself from the side panel or History never count toward it.

### Phases and roles

When you ask the agent to organise a larger piece of work into stages (plan, research, implementation, verification, testing and so on), it can declare a phase plan with the `workspace_orchestrate` tool and start each subagent inside a phase. Two spawn parameters carry this:

- **`phase`** names the phase the subagent works in. A spawn into a phase the plan does not have, or one already completed or skipped, is refused before anything is created. Results handed off from earlier phases are added to the subagent's instructions, so a later phase starts from what an earlier one found.
- **`role`** names the piece the subagent owns ("paper 07", "check of table 2"), at most 40 characters. It is the subagent's title in the side panel, on its tab, and in the count the agent gets when a stage has ended.

The side panel, `biorouter session subagents` and the terminal pane then show the plan with each phase's progress: how many of its subagents are done, running, quiet or failed. A phase may carry a decision gate, which holds every phase after it until a decision model is confident the phase met its goal, or until you pass or skip it; the agent cannot change, remove or skip a gate. A phase may also carry monitors that every subagent spawned into it starts with. See [Orchestration phases](orchestration-phases.md) for how phases are declared, gated, completed and handed off.

### Finding subagent runs later

The side panel of the chat that started them is the quickest way back to a chat's subagents, and the only place that follows one live. History hides subagent runs by default, so your session list stays a list of *your* chats. Turn on **Show subagent runs** in History and each run appears nested under the chat that spawned it as a one-line row: its name, when it ran, the model it ran on, and how it ended, as a shape and a word: Completed (a check), Blocked (a question mark), Failed (a cross) or Stopped (a stop square, for a run that ended before it finished, `incomplete` in records). A stopped run never shows the running ring. Clicking a run row opens it. A run that has not ended yet shows no status there. A chat with more than three runs shows the newest three and a **Show N more runs** row that opens the rest in place; while you search History, every matching run is shown. A run you have focused with the keyboard stays shown, in its place in the order, when newer activity pushes it out of the newest three, so the list never takes the focus away from under you.

A subagent's status survives a restart of the app or daemon: when a run ends, its final status (completed, blocked, incomplete or failed) and the first line of its result are stored with the subagent's own session. A subagent that was still running when its process went away reads as **interrupted**, never as running.

From the CLI, `biorouter session subagents <session-id>` lists a chat's subagents with the same status, model and setup the side panel shows, and the phase plan first when there is one (`--format json` for scripts, `--watch` to redraw every two seconds). Without a running daemon it reads the local session store, so a subagent that was running reads as interrupted or unknown.

In the terminal chat (`biorouter session`), the subagent pane lists the current chat's subagents with their status, under their phases when the chat has a phase plan, in the app's notation: each row leads with the same mark, a square (■) for a language model and a circle (●) for a decision model, filled by status (□ waiting to start, ▣ running, ◧ waiting for you or quiet, ■ completed, ⊠ failed, ⊟ status unknown, and ○ ◉ ◒ ● ⊗ ⊖ for a decision model) and coloured blue for running and green for completed, a run waiting for you or quiet in the terminal's own ink and a failure dim, never red or amber (the word "failed" is on its row), with the app's status words ("waiting to start", "needs an answer", "stopped"). Past three subagents, a line of marks in the order they started sits under each phase's heading (or once under the pane's when there is no plan) and wraps into a block, except under a phase of one subagent, whose row already leads with its mark, and a phase's gate leads its words with a flag, never a circle (`⚑ gate passed`, `⚐ gate blocked · needs you`, the flag in the accent while it needs you). The pane is sections, never frames, as the desktop's rail is: it opens on a dim `AGENTS` heading, the rail's word, with the counts; while decision-model subagents mix with language-model ones a key follows it, `models: ■ language  ● decision`; a dim `PLAN` heading with the phases done and the plan's title opens the phases; each phase is headed in words (never a mark, so a `●` is always decision-model work); and a dim `─` rule parts each phase from the one above. Past three subagents each group lists five rows, the ones that need a look first (waiting for you or quiet, then failed, then running, then the rest newest first, as the desktop orders them), and a dim `+N more`, so every phase of a long plan stays on screen; the selected row and the open one are drawn wherever they rank, so ↑ and ↓ still reach every subagent. The narrow strip carries the whole line of marks after its counts. It appears on its own once the chat has a subagent: beside the transcript in a terminal at least 120 columns wide, and as a strip above the input in a narrower one. The keys:

| Key or command | What it does |
|----------------|--------------|
| `Ctrl-B` | Shows or hides the pane. |
| `Ctrl-O` | Moves focus into the pane, and back to the input. |
| `↑` `↓` `Home` `End` | With focus in the pane, choose a subagent. The pane then shows its setup: model, extensions, skills, knowledge bases, tokens and tool calls. |
| `Enter` | With focus in the pane, opens the chosen subagent's chat to read. |
| `Esc` | In the pane, returns focus to the input. In a subagent's chat, returns to the parent chat, and to the pane if that is where you opened it. |
| `/subagents` | Shows or hides the pane, like `Ctrl-B`. `/subagents show` and `/subagents hide` set it either way. |
| `/subagents list` | Prints the chat's subagents, numbered in the order they started. |
| `/attach <n\|id\|name>` | Opens one subagent's chat by its number from `/subagents list`, its session id, or its name (a unique prefix of either is enough). |

A subagent's chat opened this way is read-only: it follows the child as it works (`PageUp`, `PageDown`, `↑` and `↓` scroll it), and steering or stopping it is done with `biorouter session attach` and `biorouter session cancel`, below. Typing while the pane has focus returns focus to the input, so the start of a message is never lost, and `Ctrl-C` still stops a running turn wherever focus is. `Ctrl-B` is also tmux's default prefix key; inside tmux, use `Ctrl-O` or `/subagents` instead.

`biorouter session list --subagents` nests children under their parents the way History does, `biorouter session attach` joins a live child (`--of` to pick one by parent, `--read-only` to watch without steering), and `biorouter session cancel` stops it. Steering or stopping a child needs proof that a person acted: a daemon started with a user-action key asks the terminal for the key first, and one started without — `biorouter serve` — refuses, and says so; `--read-only` still follows the child there. See [the user-action key](workspace-control.md#as-subcommands-you-type).

## Internal subagents

Internal subagents spawn biorouter instances to handle tasks using your current session's context and extensions. There are two ways to configure and execute internal subagents:

1. **Direct prompts** - Quick, one-off tasks using natural language instructions
2. **Workflows** - Reusable, structured configurations for specialized subagent behavior

### Direct prompts

Direct prompts are for one-off tasks, expressed in natural language. The main agent automatically configures the subagent based on your request.

Prompt:

```text
"Use 2 subagents to create hello.html with 'Hello World' content and goodbye.html with 'Goodbye World' content in parallel"
```

What the agent gets back, as an example of the shape and not a recorded transcript. Each call returns at once, one call per subagent:

```text
Subagent started in the background (session `20261102_7`). Its answer is added here after you
end your reply, unless it is stopped or Biorouter restarts.
```

After the agent has ended its reply, each answer arrives with its status, its text and the files it names. One count closes the stage:

```text
2 subagents: 2 answered (hello.html, goodbye.html). Go on with the user's task: a piece an
answer left undone, the next stage, or your final answer. No subagent is running now, so a reply
that starts none ends your work.
```

### Workflows

Use [workflow](../workflows/README.md) files to define specific instructions, extensions, and behavior for subagents. Workflows provide reusable configurations that can be shared and referenced by name.

Create a workflow file, `code-reviewer.yaml`:

```yaml
id: code-reviewer
version: 1.0.0
title: "Code Review Assistant"
description: "Specialized subagent for code quality and security analysis"
instructions: |
  You are a code review assistant. Analyze code and provide feedback on:
  - Code quality and readability
  - Security vulnerabilities
  - Performance issues
  - Best practices adherence
activities:
  - Analyze code structure
  - Check for security issues
  - Review performance patterns
extensions:
  - type: builtin
    name: developer
    display_name: Developer
    timeout: 300
    bundled: true
parameters:
  - key: focus_area
    input_type: string
    requirement: optional
    description: "Specific area to focus on (security, performance, readability, etc.)"
    default: "general"
prompt: |
  Please review the following code focusing on {{focus_area}} aspects.
  Provide specific, actionable feedback with examples.
```

Place your workflow file where biorouter can find it:

- Set the [`BIOROUTER_WORKFLOW_PATH`](../workflows/workflow-schema-reference.md#workflow-location) environment variable to your workflow directory
- Or place it in your current working directory

Prompt:

```text
Use the "code-reviewer" workflow to analyze the authentication feature I implemented
```

Illustrative output — a constructed example showing the shape of a review, not a real finding in any BioRouter source file:

```text
I'll use your code-reviewer workflow to create a specialized subagent for this analysis.

🤖 Subagent created using code-reviewer workflow
💭 Analyzing authentication function for security issues...
🔧 Scanning code structure and patterns...
⚠️  Security vulnerabilities detected!

## Code Review Results

### Critical Issues Found:
1. **SQL Injection Vulnerability**: Direct string interpolation in SQL query
2. **Missing Password Hashing**: Plain text password comparison

### Recommendations:
- Use parameterized queries or ORM
- Implement proper password hashing (bcrypt, scrypt)
- Add input validation and sanitization
```

## External subagents

External subagents let you bring in AI agents from other providers and platforms, enabling biorouter to coordinate and integrate your workflow with the broader ecosystem. The example below — running OpenAI's Codex CLI as an MCP (Model Context Protocol) server — is the only external subagent configuration documented here; adapting it to another agent means substituting that agent's own command and configuration file.

[Biorouter configuration file](../configuration/config-file-reference.md) (`~/.config/biorouter/config.yaml`):

```yaml
subagent:
  args:
  - mcp-server
  bundled: true
  cmd: codex
  description: OpenAI Codex CLI Subagent
  enabled: true
  env_keys:
  - OPENAI_API_KEY
  envs: {}
  name: subagent
  timeout: 300
  type: stdio
```

External tool configuration (`~/.codex/config.toml`):

```toml
# Use fast model for quick responses
# model = "codex-mini-latest"
disable_response_storage = true

# Never prompt for approval - auto-execute
approval_policy = "never"

[sandbox]
mode = "workspace-write"
```

Prompt:

```text
"Use the codex subagent to analyze my codebase structure and identify the main components"
```

Illustrative output — a constructed example of what such an analysis looks like:

```md
Based on my analysis of your codebase, here are the main components:

1. **Core Agent System** (`crates/biorouter/src/agents/`)
   - Agent orchestration and session management
   - Tool execution framework
   - Extension system integration

2. **CLI Interface** (`crates/biorouter-cli/`)
   - Command-line interface and session handling
   - Configuration management

3. **Server Components** (`crates/biorouter-server/`)
   - HTTP API endpoints
   - WebSocket communication for real-time interaction

4. **Desktop UI** (`ui/desktop/`)
   - Electron-based desktop application
   - TypeScript frontend with React components

The architecture follows a modular design with clear separation between the core agent logic, interfaces, and UI components.
```

## Suggested use cases

**Independent operations**

- Creating multiple files with similar structure
- Basic data processing tasks
- File transformations and generations

**Context preservation**

- Complex analysis that generates lots of tool output
- Specialized tasks better handled by dedicated agents
- Keeping main conversation focused on high-level decisions

**Process isolation**

- Tasks that might fail without affecting main workflow
- Operations requiring different configurations
- Experimental or exploratory work

## Lifecycle and cleanup

Subagents are temporary instances that exist only for task execution. After the task is completed, no manual intervention is needed for cleanup.

A subagent run is still recorded as its own session, and deleting the chat that started it does **not** delete the run: its transcript stays, and it moves to the top level of History (visible with **Show subagent runs** on) and of `biorouter session list --subagents`. A run can hold text you typed into it, so it is removed only when you remove it — from History, or with `biorouter session remove --session-id <id>`. The deleted chat's id is never given to a later chat, so no other chat can come to own the run.

## Subagent configuration

Subagents use the following pre-configured settings, but you can override any defaults using natural language in your prompts.

### Default settings

| Parameter | Default | How to customize |
|-----------|---------|------------------|
| **Max turns** | 25 | Set `BIOROUTER_SUBAGENT_MAX_TURNS` for all subagents, or ask for another thinking effort for one |
| **Thinking effort** | `normal` | Ask for `quick` or `deep`. `quick` also halves the max turns, `deep` doubles them |
| **Time** | No limit on a whole run. A subagent that gives no sign of work for 65 minutes is stopped and reads as an error. The limit is longer when an extension or a coding agent allows longer calls. It does not apply to a model on this computer | Follows `BIOROUTER_CONFIRMATION_TIMEOUT_SECS`, because a subagent that waits for your approval is silent too. With `0`, approval cards wait for ever and there is no limit |
| **Extensions and capabilities** | The chat's own, as they are when the subagent starts | Ask for one to be added or left out (see [Extension control](#extension-control)) |
| **Skills and Contexts** | The chat's own, as they are when the subagent starts | Ask for one to be turned on or off for the subagent (see [Skills and Contexts](#skills-and-contexts)) |
| **Model** | The default worker model, or the parent's model when none is set | Choose a default worker model in Settings, or name another chat model in your prompt (see [Model control](#model-control)) |
| **What comes back** | The subagent's final message, with its status and the files it names | Say in your prompt what the answer should hold (see [What comes back](#what-comes-back)) |

### Customizing settings in prompts

You can override any default by including the setting in your natural language request. For example:

```text
"Use subagents with quick thinking effort to list every place that reads this setting"
```

```text
"Use a research subagent with deep thinking effort to investigate quantum computing trends"
```

**Environment variable:** Set [`BIOROUTER_SUBAGENT_MAX_TURNS`](../configuration/environment-variables.md#session-management) to change the default max turns for all subagents.

### Extension control

A subagent starts with the extensions and built-in capabilities its chat has at that moment, including the ones you switched for that chat alone from the composer's `+` popover (Built-in capabilities). A capability you switched off in the chat, such as A2UI, is off in its subagents too, and one you switched on is on.

The agent can change that for one subagent when the task calls for it, and you can ask it to. For example:

```text
"Create a subagent to write a summary, but don't give it file access"
```

```text
"Use a subagent with only code editing tools to refactor main.py"
```

```text
"Start a subagent to draw the charts, and give it A2UI even though this chat has it off"
```

The spawn tool has three fields for this, and the agent names an extension by the name you see (A2UI) or by its key (`a2ui`):

- `remove_extensions` takes an extension or capability away from that subagent. It is always allowed.
- `add_extensions` gives that subagent one this chat does not have, for example one you switched off for the chat. It must be installed and not turned off in Settings: an extension you turned off in Settings stays yours to turn back on, and the agent is told to ask you. A private extension is never given to a public chat's subagent, and the refusal reads the same whether or not the extension is installed.
- `extensions` restricts the subagent to a list, by the name you see or by key. An empty list removes every extension, but Biorouter's own tools (managing workflows, schedules, the bug reporter) stay; for a subagent with no tools at all, use the `no_tools` preset below.

The changes apply to that one subagent; the chat and its other subagents keep their own setup. Workspace Control and Crew are never added or removed this way: a subagent is never given Workspace Control, and Crew comes only from a Crew grant or a Crew task. A name that matches nothing refuses the spawn, nothing is started, and the agent is told the names it can use.

Whatever is added or inherited, the subagent's own privacy tier is checked after everything above (see [A child cannot change the privacy tier](#a-child-cannot-change-the-privacy-tier)); only a preset, below, comes after it.

All of this is the same whichever model runs the subagent or its chat. A subagent on Claude Code or Codex starts with its chat's extensions and capabilities as a subagent on any other model does, calls them as tools over its own bridge (its own shell, editor and sub-agents stay off), and keeps them when you steer it or type in its tab. A Claude Code or Codex chat's subagents start from the chat's extensions too, and the three fields above work there as everywhere. Both models are public, so a private chat cannot run a subagent on either one, and a public chat's private extensions are left out of such a subagent with a note to the agent. See [the tool bridge](../providers/coding-agents/tool-bridge.md#a-subagent-holds-what-a-subagent-on-any-other-model-holds).

### Presets: a reviewer, an allowlist, a verifier

The spawn tool's `preset` field fixes what a subagent can use for its whole run. You can ask for one in plain words ("have a subagent with no tools review this paragraph", "verify the results with a read-only subagent"), and the agent can choose one itself. A preset only ever takes away: it is applied after everything above and after the privacy tier check, so it can never give a subagent more than it would otherwise get, and it never changes the subagent's tier.

| Preset | What the subagent has | Use it for |
|---|---|---|
| `no_tools` | No extension and no tool at all. It works only from what the agent writes into its instructions. | An independent review of text the agent pastes in, with no way to look anything up or change anything. |
| `only_extensions` | Exactly the extensions named in `extensions`, each one the chat itself has, with the tools they had when it started, and none of Biorouter's other tools. | A subagent that should touch one data source and nothing else. |
| `read_only` | Only tools marked read-only. Biorouter Copilot, the Biorouter Browser, Code Execution, app control, Crew and Workspace Control are removed whole; any other tool stays only if its extension marks it read-only; Developer's `text_editor` stays for viewing files and nothing else; the shell goes. | Checking work without any chance of changing it. |

What holds for every preset:

- **Nothing can be added later.** The subagent's tools are fixed once its extensions have loaded. Turning an extension on with the Extension Manager, `workspace_set_tools` from another chat, an `/ext:` mention in a message and anything else that adds a tool is refused. A tool the subagent was not given is refused whoever names it: its own model, a Code Execution script it runs, or a direct call from outside. A subagent can still never start subagents of its own or use Workspace Control.
- **It survives a restart.** The preset is stored with the subagent, so continuing it later in Biorouter (the app, `biorouter serve` or the workspace tools), after the app was restarted, holds it the same way and gives it back the tools it started with. An older version of Biorouter refuses to continue such a subagent rather than running it without its preset. One way around it is not closed: `biorouter session --resume` with the subagent's id in a terminal does not read the stored preset and starts the session with your default extensions, so continue a preset subagent from the app instead.
- **Contradictions are refused before anything starts**: `no_tools` with an `extensions` list that names anything, with `add_extensions` or with `add_skills` (an empty `extensions: []` is accepted, since it asks for nothing), or with instructions that name a file on this computer by its whole path; `only_extensions` without `extensions`, with `add_extensions`, naming an extension the chat does not have, naming Workspace Control or Crew, or with `add_skills` unless Skills is one of the named extensions (a skill is loaded through Skills).
- **Biorouter's structured-output tool stays**, because it is how a subagent started from a workflow with a response format reports. So does reading back the subagent's own earlier tool results that were too large to keep in the conversation, except under `no_tools`.

What `read_only` means, exactly:

- **Read-only is what a tool says about itself.** A tool stays when its extension marks it read-only, which means it changes nothing, not that it stays on this computer. The Decisions capability's question tool, for example, is marked read-only and still asks a decision model, which costs money; a third-party extension's own marking is taken as it stands.
- **Most of Biorouter's file and document readers mark nothing**, so they go: Knowledge, Web & Documents and Memory are not available to a `read_only` subagent. Reading files works through Developer's `text_editor`, and a reader that marks its tools read-only (Chat Recall, Skills) keeps working.

A `read_only` subagent's result also carries a working folder check. Just before the subagent starts and again when it finishes, the chat that started it records the files in the working folder by size and content hash (very large files by size and modification time) and reports the difference: no file changed, or the files that changed, appeared or disappeared, 20 of each by name. The subagent had no tool that writes, so a change means this chat, another subagent or another program changed the folder while it ran, or one of its tools wrote although it is marked read-only; either way the agent is told to check before relying on the result.

- **What is compared.** Every file in the working folder and its subfolders, and every link by its target. Left out by rule, and named in every result: ignored files, read the way git and Biorouter read them (`.gitignore`, `.ignore` and `.biorouterignore` in the folder and in every folder above it, the repository's `.git/info/exclude`, your global git excludes file and your global `.biorouterignore`); what a link points to, since a link is never followed; dependency and cache folders such as `node_modules`, `.venv`, `__pycache__` and any folder holding a `CACHEDIR.TAG` (Cargo's `target`), each by name; Biorouter's own folders (`.biorouter/tool-output/`, where it keeps oversized tool results, and its data folders); and `.git` apart from `HEAD`, `config` and `hooks`.
- **Not compared, and named.** A system or cloud-sync folder inside the working folder, a folder on another disk or a network share (the check never goes into one), and a file or folder that could not be read are each named as not compared, so the result never reads "no file changed" over them.
- **When it is not done.** A working folder that is your home folder, the root of a disk, or inside a system or cloud-sync folder is not walked at all, and the result says so. Each walk stops after 10 seconds, 20,000 files or 100,000 entries, and the run gives up on a walk that has not answered within 15 seconds, so a large folder can add up to about half a minute to a `read_only` spawn.
- **It never claims more than it saw.** "No file changed" means no file in scope changed, and the result names what was out of scope every time. When anything in scope was not compared (something above, or a walk that stopped early, which says what it did not reach), the result reads "no change was found in the part that was checked", never "no file changed". The same holds when no file was compared at all, for example because a rule in a parent folder's or your global ignore file leaves every file out: the result says no file was in scope rather than that nothing changed. When an ignore file inside the folder changed during the run, the result says a file listed as added or removed may only have moved into or out of an ignore rule; a change to an ignore file outside the folder is not seen.
- **First run only.** It runs for the subagent's first run, not when someone continues it later.

### Skills and Contexts

A subagent also starts with its chat's own skill and Context choices: the skills and Contexts you switched on or off for that chat from the composer's `+` popover. They are copied onto the subagent's own chat when it is created, so its Skills list shows them, and changing them later in either chat does not change the other.

The agent can change them for one subagent with `add_skills` and `remove_skills`, naming a skill or a bundle (`office-pdf`, `knowledge-bases`). An unknown name refuses the spawn and lists the names it can use. If the chat's own choices cannot be read, the spawn is refused rather than started on the Settings defaults, which could hand the subagent a Context the chat had switched off.

### Model control

Which model a subagent runs on is decided in this order:

1. **A model the spawn names.** You can ask for another model in your prompt, and biorouter passes it to the subagent as a provider, model, temperature or thinking effort override. A named provider or model always wins. A provider named without a model runs on that provider's own default model. The agent is told which chat providers are set up on this computer, and a spawn that names one that is not set up is refused before the subagent is created, with the names of the ones that are.
2. **The default worker model**, when one is set. It is optional and nothing is set by default. Choose it in **Models > In use > Default worker model**, or with `biorouter configure` (Settings, then Default Worker Model). It is the model a subagent runs on when the agent names none, typically a lighter or more token-efficient model than the chat's own. It is stored as `BIOROUTER_WORKER_PROVIDER` and `BIOROUTER_WORKER_MODEL`, and both must be set for it to apply.
3. **The model of the chat that started it**, which is how every subagent ran before the default worker model existed.

The [privacy tier rules](#a-child-cannot-change-the-privacy-tier) below apply to whichever model is chosen, including the default worker model. A default worker model never fails a spawn: when the rules refuse it for a chat (a public model under a private chat, or a private model under a public one), when it is a decision model, or when it cannot be started (its provider is not set up on this computer, for example), the subagent runs on the chat's own model instead, and the result the agent gets back says so once, with the reason. So a public default worker model is used by your public chats and your private chats keep their own model, with nothing to change.

The default worker model replaced lead/worker mode, in which a lead model answered a chat's first turns and a worker took over. A lead/worker setup in your config file is carried across the first time the app or the command line tool starts on this version: the old lead model becomes the model new chats start on, and the old worker model becomes the default worker model. A chat saved in lead/worker mode keeps running that way.

The model must be a chat model. A [decision model](decision-models.md) (any `baseten_decision` or `ollama_decision` model) answers a yes/no, choice or score question about the text it is sent and cannot carry out a task, so a spawn that would run on one is refused before the subagent is created. The check is made on the provider the subagent would really run on, so it also covers one that would inherit a decision model, although a decision chat never runs tools and so never spawns one today. The refusal tells the agent to give the subagent a chat model, or to call `decisions__decide`, which asks a decision model its questions about each item and returns the answers.

### What comes back

The chat that started a subagent gets its final message, not its work. The whole run stays in the subagent's own chat, which you can open from the side panel. So say in your request what the answer should hold:

```text
"Create a subagent to debug this issue. Report every step you tried and what each one showed"
```

```text
"Use a subagent to research this topic and give me the five key findings with their sources"
```

## `subagent_status` was removed

If a prompt, skill or workflow of yours names `subagent_status`, this section is for you. That tool no longer exists — its three jobs moved to the workspace tools, each of which also works for *foreground* children and for you, not just for background handles.

| `subagent_status` mode | Replacement |
|---|---|
| list (no `handle`) | `workspace_list { scope: "all", include_subagents: true, parent_session_id: "<me>" }` |
| poll one (`handle`) | `workspace_read_conversation { session_id, view: "summary" }` |
| block (`wait: true`) | Nothing to call. The agent ends its reply and the turn waits. For another chat's work, `workspace_watch { session_ids: [...], timeout_s }` |
| cancel (`cancel: true`) | `workspace_close { session_id, scope: "turn" }` |

The background *handle* mechanism itself is unchanged, and every spawn now uses it: a `subagent` call always returns the child's session id immediately instead of blocking the parent's turn, and the turn adds the answer after the parent ends its reply. What changed is the identifier: the child's **session id** is now what every one of these tools takes, in place of the old handle id.

## Security constraints

Subagents operate with restricted tool access to ensure safe execution and prevent interference with the main session.

### Allowed operations

Subagents have access to these safe operations:

- **Extension discovery**: Search for available extensions to understand what tools are available
- **Resource access**: Read and list resources from enabled extensions for context
- **Extension tools**: Use tools from the extensions it inherited from the chat that started it, or that the chat's agent added for it

### Restricted operations

The following operations are blocked to ensure subagents remain focused on their assigned tasks without affecting the broader system state:

- **Subagent spawning**: Cannot create additional subagents to prevent infinite recursion
- **Tools beyond a preset**: A subagent started with a [preset](#presets-a-reviewer-an-allowlist-a-verifier) cannot be given any tool after it starts, by anyone, in Biorouter. A terminal `biorouter session --resume` of its id does not restore its preset (see [Presets](#presets-a-reviewer-an-allowlist-a-verifier))
- **Extension management**: A subagent never changes the extensions of the chat that started it. A subagent started with a preset can never turn an extension on. If it holds the Extension Manager, it can still turn off one of its own, which only takes away (continuing it after a restart gives it back the set it started with). One without a preset that holds the Extension Manager can change its own either way.
- **Schedule management**: A subagent started with a preset holds no tool that creates, modifies or deletes scheduled tasks.

> **Note.** Subagents can browse extensions for suggestions. A subagent started with a preset cannot enable them.

### A child cannot change the privacy tier

A subagent is a session of its own, so delegation would otherwise be a way around the
[privacy tier](../security/privacy-tiers.md) of the chat that delegated. It is not: **a spawn cannot
change the tier in either direction.**

| Parent chat | Child asks for | What happens |
|---|---|---|
| Public | a public model | Runs. The child is public. |
| Public | a private model | **Refused.** A public chat cannot mint a private helper — that would be a way for a public conversation to reach private data through a proxy. |
| Private | a private model | Runs. The child starts private in its own right — its classification is derived from its own model, not copied from the parent — and the reason is recorded as `inherited:<parent id>` so the lineage is auditable. |
| Private | a public model | **Refused.** The task prompt a private chat writes is itself private context, so handing it to an externally hosted model is the leak the tier exists to stop. |

Two consequences worth knowing before you write a prompt that delegates:

- **The child's tier is decided by its own model, not its parent's.** A private parent's child is
  private because the only model it is allowed to run on is a private one — not because privacy is
  inherited by lineage. That is also why a private parent cannot read another chat *through* a
  public child: the child is judged on its own capability.
- **A public child silently loses private extensions, and is told so.** If the parent's extension
  set contains a private data extension (UCSF OMOP, CDW), a public-capability child is created
  without it rather than being refused, and the result the parent gets back names what was dropped.
  A child you asked for `extensions: []` loses nothing and is told nothing — silence there would
  read as a claim that something was removed. The same applies to an extension belonging to a
  different institution than the child's model.
- **Adding an extension cannot cross the tier either.** A public chat that asks for a private
  extension in `add_extensions` is refused before anything is started, with the same sentence an
  agent gets when it tries to turn that extension on anywhere else, and an added extension is then
  checked against the subagent's tier like an inherited one.

If a spawn is refused, the fix is not to retry: switch the chat you are delegating *from*, or start
a new chat on the model you want the work done on. The agent gets each of these refusals as a
`permission_denied` tool error, which says the same call will be refused again, rather than as bad
arguments to fix.

When a private chat is refused a public subagent, the person sees one more line under the refusal,
in the desktop card and in both terminal views (full-screen and line by line), and the agent never
does: if the whole chat may be public, they can make it public from History and then switch it to a
public model.

Every *check* above is off when privacy tiers are off (Settings → Privacy): no spawn is refused for
a tier reason and no extension is dropped for one. **The tier itself still propagates, though** — a
child born to a private parent is still stamped private, permanently, because that stamp is column
propagation rather than a check. It is deliberately outside the switch: a spawn that laundered a
private parent's mark to public while the feature was off would write that permanently, and
re-enabling the feature never revisits an existing row.

## Related documentation

- [Multiplex](multiplex.md): how to start it, how a stage of subagents runs, how runs can end, the limits and the code.
- [The Multiplex playbook](multiplex-playbook.md): how to split a large task, write a brief, check the results and stop.
- [Workspace Control capability](../extensions/built-in/workspace.md) — the extension that advertises the spawn tool, plus the cross-session tools this page's migration table points at.
- [Orchestration phases](orchestration-phases.md): declaring a phase plan, spawning into phases, and handing results forward.
- [Chat summary rail](../desktop-ui/chat-summary-rail.md): the side panel that lists a chat's subagents.
- [Workspace control](workspace-control.md): running several chats at once, and the CLI commands that reach them.
- [Subworkflows](../workflows/subworkflows.md) — the workflow-driven counterpart to subagents, registered via `sub_workflows` and exposed as tools.
- [Workflows](../workflows/README.md) — how to author the workflow files a subagent can be configured from.
- [Workflow schema reference](../workflows/workflow-schema-reference.md) — every field available in a workflow file, including where workflows are discovered.
- [Permission modes](../security/permission-modes.md) — which modes allow autonomous subagent dispatch and which disable it.
- [Privacy tiers](../security/privacy-tiers.md) — why a spawn cannot change a chat's privacy tier in either direction, and what a public child loses from its inherited extension set.
- [Decision models](decision-models.md): the yes/no, choice and score models a subagent cannot run on, the `decide` tool that screens items with them, and the monitors that watch and stop a subagent.
- [Environment variables](../configuration/environment-variables.md) — `BIOROUTER_SUBAGENT_MAX_TURNS` and the other session-management settings.
