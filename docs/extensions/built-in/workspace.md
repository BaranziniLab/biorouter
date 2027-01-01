# Workspace Control capability

> **What this is.** User guide to the built-in Workspace Control capability: the tool surface that lets BioRouter operate the workspace itself — list conversations, open them, read them, inject prompts into them, change what they are allowed to use, and delegate to subagents that run in the background, are listed in the chat's side panel, and open as a tab when you want to watch one.
> **Status:** Current.
> **Audience:** end users.

Every BioRouter conversation is a session: its own agent, enabled capabilities, loaded extensions, skills, knowledge bases and history, plus its own desktop tab when the app is running. Workspace Control gives the agent tools over that layer. Instead of telling you "open Settings and enable the single-cell skill in that other chat", it can do it; instead of a subagent being an opaque spinner, the child is listed in the chat's side panel with its status and setup, and opens as a tab you can read, talk to and stop.

This page is the user-facing account — what each tool is for, what it asks you first, and how its writes are labelled. If you are trying to *arrange* work rather than look a tool up, start with [Workspace control](../../agent-loop/workspace-control.md), which covers the tab/pane/window layout, delegating to subagents, and the terminal path. If you need the exact contract — every argument and default, the precise refusal strings, the caps — that is [the Workspace Control tool reference](../../agent-loop/workspace-control-tools.md), written for developers and for diagnosing a tool that behaved unexpectedly.

Workspace Control adds no network access of its own: every tool operates on sessions stored under `~/.config/biorouter/sessions/` and on the local daemon that runs them. What it can *grant* is another matter — pointing a conversation at a different provider sends that conversation's history to the provider's endpoint, and handing one an extension that talks to the network gives it the network. Those are exactly the changes that always ask you first; see [the always-confirm rule](#the-always-confirm-rule).

## Two tiers, and why they differ

Workspace Control **ships on, with its whole surface**. It is a capability rather than an extension, so a fresh install already has every tool on this page, including `workspace_set_tools`, which re-tools and re-points *other* conversations. The smaller roster is not what you start with; it is what is left when you have switched Workspace Control **off** and the session may still delegate.

| Tier | When you get it | What the agent can do |
|------|----------------|-----------------------|
| **Full workspace control** (default) | Automatic. The `workspace` capability is enabled out of the box and its tool list is not narrowed. | Everything in the row below, plus `workspace_set_tools` (change another conversation's capabilities, extensions, skills, model, or knowledge bases), `workspace_open`, and `workspace_read_panel` (with `capture: true` for a screenshot). |
| **Delegation only** | You turned the `workspace` capability off, but the session may still delegate. BioRouter then loads a fixed eight-tool list: `subagent`, `workspace_list`, `workspace_read_conversation`, `workspace_send_prompt`, `workspace_close`, `workspace_watch`, `workspace_orchestrate`, `workspace_monitor`. | Spawn subagents and supervise them, in phases when you ask for a staged run, with decision-model monitors on them; see which conversations exist and which are running; inject a prompt into one. |

The split is no longer "your own children versus everyone else's": an injection may go to any conversation the session can see. What separates the tiers now is **capability change versus message**: the delegation tier can *talk to* another conversation, and only the full surface can *re-tool* one or mint and move tabs. Four of the delegation tier's tools stay child-scoped whatever the write rule says: `workspace_read_conversation`, `workspace_close` and `workspace_watch` are confined to direct subagent children by `refuse_unless_direct_subagent_child`, which is a separate mechanism from the privacy matrix and did not move, and `workspace_monitor` asks the same check on every call that names another chat (it also takes the calling chat itself, with `session_id` left out). `workspace_orchestrate` reads and writes only the calling chat's own plan.

Concretely, when the capability is off and delegation is permitted by your [permission mode](../../security/permission-modes.md), BioRouter can inject the restricted Workspace roster as derived session state. An explicit Workspace entry is never downgraded to delegation-only mode.

### Turning it off, and back on

In the desktop app, **Extensions** is its own destination in the left sidebar (not a Settings tab). Open it and switch **Workspace Control** off or on.

From the CLI:

```bash
biorouter configure
```

Choose `Toggle Extensions`, then toggle `workspace`.

> **Note.** Subagents never get Workspace Control themselves, in either tier — a child cannot spawn grandchildren, and cannot steer its own parent.

## The tools

Ten `workspace_*` tools plus `subagent`. The two that supervise delegated work, `workspace_orchestrate` and `workspace_monitor`, come last. You do not call these; you ask in plain language and BioRouter picks. The examples show the request and the call it turns into.

### `workspace_list`

Lists conversations — id, name, type, whether a turn is running, parent, enabled extensions, active knowledge base, and GUI tab placement.

> "What am I running right now?" → `workspace_list { scope: "running" }`

Pass `parent_session_id` (your own id) to enumerate the subagents you delegated to; results are paged (`offset`/`limit`, default 50, max 200) rather than silently truncated.

### `workspace_read_conversation`

A structured read of any conversation, in one of four views: `summary` (head/tail digest), `transcript` (prose), `tool_calls` (exactly what its agent did), `spawn_context` (how a subagent was started).

> "What did that other chat actually do to my repo?" → `workspace_read_conversation { session_id: "…", view: "tool_calls" }`

Hidden sessions are refused. Reads are recorded as tool calls in the *reading* conversation, so there is always an audit trail of who read what.

### `workspace_send_prompt`

Injects text into **any** conversation the agent can see — a subagent it spawned, or a chat you opened that it has never touched. `mode: "turn"` starts its agent on the text (it must be idle), `mode: "steer"` redirects it mid-turn (it must be running), `mode: "note"` leaves context without running anything. The message appears in that conversation's tab **as it is sent**, with no reload.

The one boundary is privacy: a chat on a public model cannot inject into a conversation marked private, and a chat on your institution's own model injecting into a public one asks you **the first time**, showing the exact text it would send. Read "the first time" literally — the approval is remembered per pair of conversations, not per message, so once you have approved one write from chat A into chat B, later writes on that pair go through without asking. That is the deliberate trade (a card on every message is a card nobody reads), and it is the thing to know before approving one: you are agreeing to the channel, not just to the text in front of you. The tool's instructions also tell the agent to use it only when it genuinely needs to — you may be reading the conversation it interrupts.

> "Tell the QC chat to stop at step 3 and summarise." → `workspace_send_prompt { session_id: "…", text: "Stop at step 3 and summarize.", mode: "steer" }`

Add `wait: "final_message"` to park until the target answers and get its reply back inline (default 120 s, max 270 s). The reply comes back whole, together with a **verdict** the agent can act on: `completed`, `declined`, `errored`, `timed_out` or `cancelled`. `declined` is the one to know about. The other conversation receives the text as a message from another agent, not from you, and is told to treat it with less trust than your own words, so it may refuse, especially when asked to run something. When it does, the agent is told it was *declined*, in the other conversation's own words, and that nothing was done. It used to be told only that the turn had finished. Every injection is permanently labelled; see [provenance](#provenance-injected-messages-are-labelled-forever).

### `workspace_set_tools`

Changes what a conversation may use: add or remove extensions, add or remove skills **for that conversation only**, switch its provider and model, or set its knowledge bases.

> "Give the transcriptomics chat the single-cell skill." → `workspace_set_tools { session_id: "…", add_skills: ["single-cell"] }`

A model change takes effect on the target's next turn; a turn already running finishes on the provider it started with. Adding a skill here never edits your machine-wide skill preferences. Some of these changes always ask you first — see [the always-confirm rule](#the-always-confirm-rule).

### `workspace_close`

Closes a conversation down at one of three scopes. `tab` closes its GUI tab only — the session and any running turn survive. `turn` cancels the turn it is running (idempotent; not an error when it is already idle). `agent` cancels and evicts its agent, keeping the session record.

> "Stop that runaway subagent." → `workspace_close { session_id: "…", scope: "turn" }`

### `workspace_watch`

Parks until one (or all) of the named conversations finishes its current turn, and reports why it ended. This is what the agent should use to wait for another conversation, never a polling loop. To collect the subagents it started, it ends its reply instead, and the turn waits for them.

> "Tell me as soon as any of those three chats is done." → `workspace_watch { session_ids: ["…", "…", "…"], mode: "any" }`

You can wait on up to 32 sessions per call. The default in-turn wait is 120 seconds and the maximum is 270 seconds. If it times out, the sessions keep running and the agent can watch again.

### `workspace_open`

Opens or focuses a conversation **you** own. Pass `session_id` to bring an existing one up, or `new` to start a fresh one — then `new.kind` is required and must be `"user"` (working directory defaults to the current conversation's; extensions, knowledge bases and a first prompt are optional).

> "Start a separate chat for the figure work and give it the plotting extension." → `workspace_open { new: { kind: "user", extensions: ["developer"], prompt: "Draft the figure panel layout" } }`

`placement` is `tab` (default), `split` or `window`; `focus` defaults to **false**, so a new tab never steals the composer you are typing in.

**It cannot delegate.** `new.kind: "sub_agent"` is refused, with a result pointing the agent at `subagent`. A conversation this tool creates is yours: it has no parent, so it is never nested under the agent in History and never appears in "Show subagent runs". That separation is structural rather than advisory ([#111](https://github.com/BaranziniLab/biorouter/issues/111)) — see the [session metadata contract](../../agent-loop/session-metadata-contract.md).

### `workspace_read_panel`

Reads what the preview panel is showing right now: the rendered document, figure, file or live web page. It returns the panel's **text** by default, which the agent can act on; `capture: true` returns a screenshot instead, for judging how something looks or for a panel that is an image with no readable text. `session_id` defaults to the calling conversation.

> "What does the page in the panel actually say?" → `workspace_read_panel {}`

### `subagent`

The one spawn tool. Delegates to a fresh agent with its own context window. The child runs **in the background** and opens no tab: when the app is open it is listed in the side panel of the chat that started it (the chat summary), with its status, model and setup, and clicking its row opens it as a tab you can watch and talk to.

> "Delegate checking the test suite to a subagent." → `subagent { instructions: "Run the test suite and report failures" }`
>
> "Delegate it to a subagent I can watch in a tab." → `subagent { instructions: "Run the test suite and report failures", placement: "tab" }`

A tab opens at spawn only when one is asked for or the setting below is on:

- **`placement`** (`tab`, `split` or `window`) asks for a tab in that place.
- **Settings → Chats → Open tabs automatically → Always** requests a background tab for each new subagent. It is stored as `BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS` and is **off** by default.

**Never** under **Open tabs automatically** ([Focus etiquette](#focus-etiquette)) wins over both: with it on you get a notification instead of a tab. The parent is told when a tab that was asked for did not open, so it never tells you about one that did not.

The child's answer needs no further call. The parent ends its reply, Biorouter waits, adds the child's final answer to the chat, and the parent goes on. With many children it also gets a count that names each one and how it ended. The parent receives the answer and not the work, which is why it may follow up with `workspace_read_conversation view:"tool_calls"` to check what the child really did. Full detail in [Subagents](../../agent-loop/subagents.md), and for many children at once in [Multiplex](../../agent-loop/multiplex.md).

### `workspace_orchestrate`

Runs delegated work in phases when you ask for a staged run: the agent declares the phases, spawns each subagent into one, and closes a phase once its subagents are done. A phase may carry a decision gate, which holds that phase and every phase after it until a decision model is confident the phase met its goal.

> "Research the options, have two agents implement the best one, then verify it, and don't verify until the tests pass." → `workspace_orchestrate { action: "plan", title: "…", phases: [ …, { id: "build", …, gate: { questions: { tests_pass: "Do the results show every new test passing?" } } }, … ] }`

**A gate binds the agent.** Once a phase has a gate, whoever set it (the agent, you, or the workflow the chat started from), the agent cannot change, remove or skip it, and cannot start, spawn into or complete a phase it holds. Each attempt is refused with a sentence that says what holds it and that nothing was changed. A gate the agent declares needs a threshold of at least 0.50, and its model is checked against the chat when it is declared. Only you can set, replace, remove, pass, skip or retry a gate: from the gate chip in the chat's side panel, with `biorouter session gates`, or over HTTP. Full detail in [Orchestration phases](../../agent-loop/orchestration-phases.md#decision-gates).

### `workspace_monitor`

Puts decision-model monitors on a subagent the agent started, lists them, or takes off the ones the agent set. A monitor is a yes/no question a decision model answers from the subagent's newest messages; when the answer reaches the threshold it stops the subagent's turn or steers it.

> "Keep an eye on that subagent and stop it if it starts editing files outside src/." → `workspace_monitor { action: "add", session_id: "…", monitors: [{ name: "Off task", question: "Is the agent editing files outside src/?", threshold: 0.8, action: "stop" }] }`

It reaches the agent's own chat (leave out `session_id`) and its direct subagents, nothing else. On a private chat, a monitor on a public model is refused with a sentence telling the agent that only you can change whether the chat is private. A subagent holds at most 4 monitors set by an agent, within 8 in all, and the agent may change or remove only the ones it set, never yours. Each monitor's model is checked against the subagent's chat before it is stored, and an add from a chat on a model inside your institution to a public subagent shows you the monitors on an approval card first. Full detail in [Workspace Control tool reference](../../agent-loop/workspace-control-tools.md#workspace_monitor) and [Monitors on subagents](../../agent-loop/decision-models.md#monitors-on-subagents).

## The always-confirm rule

Some capability changes ask you first **in every permission mode, including Fully Automatic**. This is deliberate: a background agent quietly handing another conversation a shell is exactly the case an approval mode would otherwise have already answered for.

A confirmation card appears when a `workspace_set_tools` call:

- **adds a process-spawning capability or extension** (Developer, Biorouter Copilot, Code Execution, and anything the config describes as running a command), or one that sends the conversation's traffic to a remote endpoint;
- **removes a security-relevant capability** — today Workspace Control itself or the Extension Manager, both of which are how a change stays visible from inside the target;
- **removes an extension you configured explicitly** in `config.yaml`;
- **switches the conversation's provider**, which sends its whole stored history to that provider's endpoint;
- **adds a skill**, which injects instructions into the target's prompt.

The same rule covers `workspace_open { new: { extensions: […] } }`. The field name is retained for compatibility and may carry capability or extension identifiers; the effective classification remains visible in the new conversation.

The card names the target conversation and the specific reason, and says outright that it appears in every mode.

**You are only asked about changes that can actually be made.** Before the card is raised, Biorouter checks the whole request the way the change itself would: that the conversation exists and may be changed from here, that every extension named is really installed or enabled there, that a knowledge base named really exists, that the provider and model are real. If any of it cannot happen, there is no card — the agent is told why, in the same words it would otherwise have got after you approved. The common case is a **built-in capability** such as A2UI: it is part of Biorouter, not an installed extension, so this tool cannot remove it from another conversation, and the agent is told exactly that instead of asking you to approve a removal that would then fail.

## Provenance: injected messages are labelled forever

Cross-session writes are labelled in storage, not just in the UI. Every message carries its origin, and the transcript renders a small chip beside it:

- **injected by *&lt;conversation&gt;*** — another agent wrote this through `workspace_send_prompt`;
- **direct user message** — you typed it, including into a subagent's tab;
- **spawn context** — the instructions a subagent was started with.

Ordinary same-session messages have no chip. Because the label is stored rather than drawn, it survives reload and History — you can always tell later which words in a conversation were yours.

One caveat for exports: `biorouter session export` keeps provenance in `--format json` and `--format yaml`, which serialise the stored messages whole. The default `--format markdown` renders content for reading and does not carry it, so export as JSON or YAML if the labels are what you need.

Mutations are also announced live: the target tab gets a toast when another agent injects a prompt, changes its tools, or closes it. Silent cross-session action is not a supported configuration.

## Focus etiquette

Tabs the agent opens, including a subagent's tab when one opens at spawn, open **in the background**: they never steal the composer you are typing into. A subagent opens no tab at all unless one was asked for or Open tabs automatically is set to Always; see [`subagent`](#subagent).

If you would rather not have tabs appear at all, choose **Settings → Chats → Open tabs automatically → Never**. With it on, the daemon downgrades every focus-stealing frame (`open_tab`, `open_window`, `activate_tab`) to a notification naming the conversation, and tells the model no tab was opened so it cannot claim otherwise. The work still runs; open it from the chat's side panel or from History when you want it. It also overrides a spawn's explicit `placement`. The setting is stored as `WORKSPACE_ANNOUNCE_ONLY` and is **off** by default.

When subagents do open tabs at spawn, there is a second limit: at most **4** children *running at once* get a tab from the same parent (`BIOROUTER_WORKSPACE_MAX_VISIBLE_CHILD_TABS` to change it). A fan-out of ten spawns with tabs asked for is not a tab storm: the fifth child onward runs in the background, is listed in the chat's side panel and in History under its parent, and is readable with `workspace_read_conversation`. A spawn is never refused for this reason, and the parent is told which children did not get a tab.

The cap counts live children, not open tabs: a slot is released when its child finishes, so a parent that spawns four, waits, and spawns four more gets tabs both times. It bounds the burst, not how many subagent tabs you can end up with in a long conversation, and closing them is yours to do. Tabs you open yourself from the side panel or from History never count toward it.

## Without the desktop app

There is nothing GUI-shaped in the contract, but the surface is not identical without one. Three configurations, and the difference between the second and third is the **daemon**, not the window:

**Desktop app (daemon + window).** Everything above.

**A bare `biorouterd` with no window attached.** All the machinery is there; only the display is missing. `workspace_list` reports `gui_attached: false`, sessions are still created and still run, and the tool result says plainly that no tab was opened rather than pretending one was. `workspace_close { scope: "tab" }` has nothing to close and says so. One real restriction: if your machine is in an **approval** permission mode, `workspace_send_prompt mode:"turn"` is **refused** rather than started, because a tool confirmation raised by a turn nobody is watching would sit unanswered until it timed out. The error says so and points you at `mode: "note"`.

**Standalone `biorouter` in a terminal, with no daemon.** The tools that *inspect* work — `workspace_list`, `workspace_read_conversation`, `workspace_watch` (which reads the background-handle registry, so it still knows a child is running), `workspace_send_prompt mode:"note"`, and `subagent` itself. The tools that need something to *drive* a session do not, and each refuses by name rather than failing obscurely: starting a new session, `mode:"turn"`, `mode:"steer"`, setting knowledge bases, and `workspace_close` at `turn` or `agent` scope all answer *"requires the BioRouter daemon"*. Start `biorouterd` (or open the app) if you need them.

The CLI covers the same ground from the other side. These are commands *you* run, and they do **not** all sit in the same configuration: the ones that only read or write the session store on disk are fine in the third (they go through a daemon when one is reachable), while the four that drive a live turn go over HTTP to `biorouterd` and need the second, which is why `session watch` says "requires a running daemon" in its own help.

| Capability | CLI | Needs `biorouterd` |
|------------|-----|--------------------|
| List conversations, including subagent runs | `biorouter session list --subagents` | no — but the live/done marks do |
| Read a conversation | `biorouter session export --format …` | no |
| Inject a prompt | `biorouter session send` | yes |
| Wait for a turn to finish | `biorouter session watch` (exits on Finish/Error; add `--follow` to keep watching past it) | yes |
| Cancel a turn, and stop the subagents it started | `biorouter session cancel` | yes |
| Watch or steer a live session | `biorouter session attach` (`--of` to pick a subagent, `--read-only` to observe without participating) | yes |
| Set, list or remove a chat's monitors (a subagent's included) | `biorouter session monitors` | no, but copies onto running subagents need it |
| See, set, remove, pass, skip or retry a phase's gate | `biorouter session gates` | no |

The listing is the one hybrid. Its rows come off disk, so it always prints; only the `● live` / `○ done` marks beside subagent runs are the daemon's to answer, and a run whose state could not be asked for reads `· state unknown` instead of the command failing.

Two capabilities deliberately have no CLI counterpart: spawning (it is a tool the model calls, and it already works inside `biorouter session`) and `workspace_set_tools` (reconfiguring another session from a terminal is out of scope; `biorouter extension` / `biorouter skill` are machine-wide, not session-scoped).

## Pairs well with Chat Recall

Workspace Control operates the live workspace. [Chat Recall](chat-recall.md) searches past conversations by content and starts on by default for new chats. Each capability has its own setting.

## Related documentation

- [Multiplex](../../agent-loop/multiplex.md): how a chat runs many subagents in stages.
- [The Multiplex playbook](../../agent-loop/multiplex-playbook.md): how to split a large task, with six worked examples.
- [Workspace control](../../agent-loop/workspace-control.md) — the how-to companion to this page: arranging tabs, panes and windows, delegating, the caps you will meet, and the terminal path.
- [Workspace Control tool reference](../../agent-loop/workspace-control-tools.md) — the developer-facing contract for these tools: exact arguments, defaults and clamps, every refusal string, and the two places a tool reports success it did not earn.
- [Subagents](../../agent-loop/subagents.md) — the side panel and the subagent tab, steering a child, the fan-out cap, and the `subagent_status` migration note.
- [Chat Recall capability](chat-recall.md) — the complementary tool for searching past conversations by content.
- [Tool routing](../../agent-loop/tool-routing.md) — the routing table that separates Workspace Control from Chat Recall, Memory and the knowledge base.
- [Permission modes](../../security/permission-modes.md) — which modes allow autonomous delegation and how mutating tools are graded.
- [Agent workspace control (BR-71 design)](../../agent-loop/designs/agent-workspace-control.md) — the design of record, including the §5 permissions and abuse-resistance analysis.
- [Extensions, skills, and MCP agents](../extensions-and-skills-guide.md) — how extensions are enabled and configured generally.
