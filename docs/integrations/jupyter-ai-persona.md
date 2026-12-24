# Biorouter persona for Jupyter AI

> **What this is.** The reference for the Jupyter AI integration: how the `@Biorouter` persona
> connects a Jupyter AI chat to a fully configured Biorouter agent over ACP, which versions the
> stack is pinned to and why, and the record of the acceptance runs that verified it.
> **Status:** Current, for package version 0.2.0. The persona ships in
> [`integrations/jupyter-ai/`](../../integrations/jupyter-ai/README.md) and landed on `main` in
> commit `708390d8`. The verification sections are dated records of specific runs; everything above
> them describes how the integration behaves now.
> **Audience:** developers working on the integration, and maintainers deciding whether to move
> the pinned JupyterLab / Jupyter AI versions.

Jupyter AI is JupyterLab's chat extension. Its *personas* are the chat participants a user
`@`-mentions, and its **ACP** (Agent Client Protocol) support lets a persona delegate a whole turn
to an external agent process instead of calling a model itself. This integration registers Biorouter
as one such persona: `@Biorouter` in a Jupyter AI chat runs the same agent as the desktop app and
the CLI — same model, providers, extensions, skills, workflows, knowledge bases, permissions, and
biomedical agents (SPOKE, OMOP, CDW) — inside the notebook.

## How it works

The integration is a thin `BaseAcpPersona` subclass registered through the `jupyter_ai.personas`
entry-point group. It launches `biorouter acp` over stdio and leaves model, extension, skill,
workflow, and permission ownership inside Biorouter:

```text
Jupyter AI chat
  -> Biorouter persona (`BaseAcpPersona` subclass)
  -> `biorouter acp` over stdio
  -> Biorouter Agent
      -> configured platform extensions (`skills`, `extensionmanager`, etc.)
      -> configured built-in and external MCP extensions
      -> Jupyter's notebook MCP server forwarded during ACP session creation
```

The implementation follows the
[`jupyter_ai.personas` contract](https://jupyter-ai.readthedocs.io/en/stable/developers/entry_points_api/personas_group.html)
and uses Jupyter AI's ACP base class for message processing, session recovery, streaming, tool-call
display, permission requests, cancellation, and MCP server forwarding. The package adds the parts
that the base class lacks:

| File | What it holds |
|---|---|
| `persona.py` | finds the executable (`BIOROUTER_EXECUTABLE`, else `biorouter` on `PATH`, else `PersonaRequirementsUnmet`), the persona's name and avatar, the queue, the restart and what the chat says about them |
| `client.py` | the ACP client: notices that the process ended, keeps a replay out of the chat, adds the JupyterLab block to a prompt |
| `process.py` | starts the process, passes its error output on to JupyterLab's terminal and keeps the last error |
| `context.py` | the text of that block |
| `settings.py` | `c.BioRouterSettings`, read from `jupyter_server_config.py` |
| `pyproject.toml` | the entry point `biorouter-acp = jupyter_ai_biorouter.persona:BioRouterAcpPersona` and the pinned versions |

The integration uses the public `biorouter acp` subcommand, so the same ACP surface serves any other
ACP-speaking host. The persona sets `BIOROUTER_ACP_CLIENT=jupyter-ai` in the process it starts, which
keeps `/dictate` out of the chat's command list.

All chats in one JupyterLab share one `biorouter acp` process and one client. Each chat has its own
session, and its working folder is the folder of its `.chat` file.

## How a chat behaves

- **One message at a time.** `jupyter-ai-acp-client` 0.1.5 cancels a running turn's approval cards
  and hides its text as soon as a second prompt reaches the client. The persona holds the second
  message until the first turn ends, and says once per running turn that a message is waiting. Stop
  works as before: it ends the running turn, then the waiting message runs.
- **A stopped process.** The client waits for every answer and for the end of the process at the
  same time. When the process ends first, each chat with a running turn says that Biorouter stopped,
  that steps may already have run and that a command may still be running, and its open cards close.
  The next message starts the process again and opens that chat's session on it. The client never
  sends the unfinished prompt again. Biorouter still has it in the session, so it stores a note that
  the turn was cut off before it takes the new message
  ([cancellation](../agent-loop/turn-cancellation-and-process-reaping.md#a-turn-that-ended-with-its-process)).
  Without the note the model reads both messages as one request and can run the old one again. The other
  chats open their own sessions on the new process with their next message.
- **Shutting down JupyterLab.** Jupyter AI sends the process `SIGINT` and `SIGTERM` and kills it after five
  seconds. Biorouter uses that time to end its running turns, their commands and its background jobs.
  A process that crashes or is killed at once cannot do that, so a command can outlive it. Closing
  the browser tab ends nothing: the process and its turns go on.
- **A process that cannot start.** When the process ends before it answers `initialize`, the chat
  shows the last error it wrote, if any, shortened, and what to do next. The whole output is in the
  terminal that runs JupyterLab.
- **A reopened chat.** Jupyter AI keeps the chat's text in the `.chat` file, and Biorouter replays the
  session when it is loaded. The client leaves the replay out of the chat and keeps only the list of
  commands. It covers everything Biorouter sends up to and shortly after the answer to
  `session/load`, so a notice for the person has to follow later or come with the next turn. If the
  session cannot be opened, the chat gives the reason and says that a new session was started.
- **The end of a reply.** The ACP library passes on an answer before the updates that were sent
  ahead of it. The client waits for those, so the last words stay in the reply they belong to and the
  typing sign goes off.
- **What Biorouter is told.** The first prompt carries a second text block after the person's words:
  JupyterLab's root folder, the chat's folder, and the rules for open notebooks that the
  [README](../../integrations/jupyter-ai/README.md#run-notebooks-safely) gives the person. It is sent
  again when a folder changed or the process was started again. The chat does not show it. It is left
  out of a slash command, because Biorouter reads a command only when nothing else is sent with it.
  When the person's message is one short question, `_meta["org.biorouter/topic"]` carries it, so
  that the extra block does not stop the question from naming the chat.

## Settings

`c.BioRouterSettings.only_extensions` starts the process as `biorouter acp --only-extensions a,b`,
and an empty list as `biorouter acp --extensions client-only`. A list can only narrow what Biorouter
has turned on. It needs Biorouter 1.96.1 or later: an older one refuses the option, and the chat says
to update it. Biorouter also refuses to start with a name that it has no extension for. The chat then
shows the name and the ones Biorouter has, and says to correct the setting and restart JupyterLab,
which reads its configuration only as it starts. A name that is empty, holds a comma or starts with a
hyphen is refused, and the persona does not load, because a list that is silently ignored would leave
every extension available.

## Known limits of the packages underneath

These are faults in other projects. The README tells people how to work around them, and the block
above tells the agent.

- **`jupyter-server-documents` 0.2.6 with Jupytext.** The server keeps its copy of a notebook after
  the page closes. For a paired notebook, Jupytext reports the text file's time, so the server does
  not notice a run that changes only the `.ipynb`, and its next save puts the older copy back.
- **`jupyter-server-documents` 0.2.6, deleted file.** If the file of an open notebook is missing when
  the server loads it again, later loads can wait without end, and so can the notebook tools.
- **`jupyter-server-mcp` 0.2.3.** The notebook server listens on this computer, port 3001, without a
  password. The [README](../../integrations/jupyter-ai/README.md#the-notebook-server-on-port-3001)
  says how to turn it off.
- **`jupyter-ai-acp-client` 0.1.5.** An attachment is passed on as a file, without the cells or lines
  that were selected in it.

## Compatibility

| Component | Pinned version |
|---|---|
| Jupyter AI | 3.0.1 |
| JupyterLab | 4.5.9 |
| `jupyter-ai-acp-client` | 0.1.5 |
| `jupyter-ai-persona-manager` | 0.0.12 |
| Python (JupyterLab environment) | 3.10 to 3.12 |

JupyterLab 4.5.9 is intentionally pinned because Jupyter AI 3.0.1's frontend extensions are
incompatible with JupyterLab 4.6's `@jupyter/ydoc` major version. Python is capped at 3.12 because
Jupyter AI 3.0.1 does not yet support 3.13+, and 3.10 is the oldest version that
`jupyter-ai-acp-client` 0.1.5 installs on.

`jupyter-ai-acp-client` is pinned to one exact version, because the queue, the restart and the replay
handling use names that its authors may change. The package also checks for the names it needs when
it runs. Without them a chat still works, but a stopped process then needs a restart of JupyterLab.
Before moving the pin, run the package's tests against the new version and read its changes to
`default_acp_client.py` and `base_acp_persona.py`.

## Installing and running

The install, run, verify and troubleshooting steps live with the package, in
[`integrations/jupyter-ai/README.md`](../../integrations/jupyter-ai/README.md), so that the commands
sit next to the `pyproject.toml` they install. In outline: create a Python 3.12 virtual environment,
install the pinned JupyterLab and Jupyter AI into it, install this package into the *same*
environment, then start JupyterLab from that environment with `BIOROUTER_EXECUTABLE` pointing at the
`biorouter` binary you want (or with `biorouter` already on `PATH`).

## Acceptance tests

The suite the integration is verified against:

1. Build and install the persona package into JupyterLab's Python environment.
2. Verify the `biorouter-acp` entry point loads.
3. Restart JupyterLab and confirm `@Biorouter` appears in the mention menu.
4. Create an ACP session and load the `about-biorouter` skill.
5. Call the Developer capability and verify a deterministic marker.
6. Verify Jupyter's notebook MCP tools are visible to Biorouter.
7. Confirm tool calls in both Jupyter AI and the persisted Biorouter session.

### 2026-07-17 — first full run

All acceptance tests passed. Jupyter AI loaded the `biorouter-acp` entry point, initialized a
Biorouter ACP session, displayed `@Biorouter`, and received an agent reply. A second ACP turn loaded
the `about-biorouter` skill, ran `developer/shell` with the deterministic
`BIOROUTER_JUPYTER_ACP_EXTENSION_OK` marker, and read `Untitled1.ipynb` through
`jupytermcpserver/read_notebook`. The completed tool graph and successful tool responses were
verified in Biorouter session `20260717_27`.

### 2026-07-21 — re-verification after the rename

Re-verified after the folder was renamed to `integrations/jupyter-ai`, the avatar was swapped to the
current Biorouter mark, and the docs were refreshed. Testing ran against the packaged release binary
(`BIOROUTER_EXECUTABLE=target/release/biorouter`) using the default provider — UCSF Versa
`gpt-5.5-2026-04-24` (`versa_azure`) — in a Python 3.12 venv with the pinned `jupyterlab==4.5.9` /
`jupyter-ai==3.0.1` stack, driving JupyterLab over CDP. Four capability suites passed against
Biorouter session `20260722_2`:

- **Extension execution.** A Code Execution tool call ran a shell command and the reply contained the
  exact single-use marker it emitted, proving real execution rather than a hallucinated result.
- **Knowledge bases.** The agent enumerated both installed bases (`Soul`, `brainstorm`), correctly
  reported `brainstorm` as active, and summarized its actual contents (curated biomedical/genomics
  notes on GWAS, pleiotropy, spatial transcriptomics, etc.) — i.e. it queried the KB, not just its
  names.
- **Skills.** The agent listed the full real skill catalog via its skills tool, including
  extension-bundled skills (`bioroffice-*`, `spoke-knowledge-graph`, `omop-phenotype-query`, the
  `tcr-bcr-analysis-*` family, `update-soul`, …) it could not have produced without invoking the
  tool.
- **Concurrent messages.** Three `@Biorouter` prompts submitted in rapid succession were queued and
  answered serially in order, each returning its exact requested token with no dropped, interleaved,
  or errored turn.

This run found no fault. It did not look at whether earlier text stayed visible during the
concurrent messages, at a reopened chat, or at a process that stops. Those had faults, fixed in the
next run.

### 2026-12-21: queue, restart, replay and settings

Package 0.2.0 was checked in JupyterLab 4.5.9 with Jupyter AI 3.0.1, in a browser, with the tests'
stand-in for `biorouter acp` in place of Biorouter:

- A second message during a reply waited, the running reply stayed visible and finished, and then
  the second message was answered.
- An approval card stayed open while another message waited, and Allow still reached the agent.
- When the process ended during a reply, the chat said so, and the next message started a new process
  on the same session.
- After a restart of JupyterLab the chat had the same 15 messages as before, and no process was left
  over from the first run.
- `only_extensions` from `jupyter_server_config.py` reached the command line, and the two lines that
  turn off the notebook server left its port closed.

The persona was then run without a browser against a development build of `biorouter acp`, on UCSF
Versa `gpt-5.5-2026-04-24`. The model named both folders and said it would run an open notebook with
the notebook tools. The first question named the chat in Biorouter's history. After the process was
killed, the next message was answered from the same session, and reopening the chat added no message.
That build did not have `--only-extensions` yet, so the option was checked only up to the command
line.

## Repository checks

Run these from the repository root when changing the integration or the ACP surface beneath it.

```bash
# the package's own tests (from the JupyterLab environment you installed it into);
# the `Jupyter AI package` job in frontend.yml runs them on every pull request
python -m unittest discover -s integrations/jupyter-ai/tests

# the entry point is discoverable
python -c "from importlib.metadata import entry_points; \
  print([e.value for e in entry_points(group='jupyter_ai.personas') if e.name=='biorouter-acp'])"

# the ACP surface the persona drives
cargo fmt --all -- --check
cargo build -p biorouter-cli --bin biorouter
cargo test -p biorouter-acp
```

At the 2026-07-21 run, `cargo fmt --all -- --check` and `cargo build -p biorouter-cli --bin
biorouter` passed, and `cargo test -p biorouter-acp` ran 26 passing tests plus one unrelated
current-`HEAD` fixture failure: `test_acp_with_builtin_and_mcp` still expected the older
`lookup/get_code: Get the code` discovery text while the tool-search response had moved on to a
complete import and signature. No Rust source was changed by this integration.

Re-measured on 2026-07-26: the package's 5 unit tests of that time pass, the entry point resolves to
`jupyter_ai_biorouter.persona:BioRouterAcpPersona`, `cargo fmt --all -- --check` is clean, and
`cargo test -p biorouter-acp` is now fully green at 28 passing tests — the stale fixture above has
since been fixed on `main`.

## Related documentation

- [`integrations/jupyter-ai/README.md`](../../integrations/jupyter-ai/README.md) — install, run, verify and troubleshoot the package itself
- [biorouter CLI command reference](../cli/command-reference.md) — the `biorouter acp` subcommand this persona launches
- [Extensions, skills, and MCP agents](../extensions/extensions-and-skills-guide.md) — what the agent brings with it into the notebook
- [Permission modes](../security/permission-modes.md) — how tool approval behaves when the prompts surface in a Jupyter AI chat
