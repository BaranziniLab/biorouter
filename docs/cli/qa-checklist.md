# BioRouter CLI QA checklist

> **What this is.** The end-to-end verification script for the `biorouter` CLI and its terminal UI: a per-surface checklist of things to exercise, the log of bugs found and fixed during the pass that produced it, and the list of GUI-parity gaps that pass identified.
> **Status:** Current — it describes the shipped CLI surface (a full-screen terminal user interface, or TUI, by default on a TTY, `BIOROUTER_CLI_CLASSIC` for the classic read-eval-print loop (REPL), and the `knowledge` / `extension` / `skill` / `workflow` / `schedule` subcommands). The checklist itself records no date, version, or commit for the pass, so re-confirm the **[verified]** marks against whatever build you are testing.
> **Audience:** maintainers running CLI QA

This file holds three related things about one QA pass, in order: the checklist proper, grouped by CLI surface; the defects that pass found and fixed; and the features the GUI has that the CLI does not. Read the checklist to run a pass; read the other two sections to know what has already been dealt with and what is known-missing by design. For what each command and flag is supposed to do, see the [CLI command reference](command-reference.md) — this page verifies that surface, it does not define it.

## Status legend

| Tag | Meaning |
|---|---|
| `[verified]` | Exercised headlessly in this pass and confirmed working. |
| `[manual]` | Requires a real interactive terminal (raw-mode TUI keystrokes) or a live provider. Steps are given; run them by hand. |
| `[audited]` | Verified by code review plus automated `TestBackend`/unit tests. Cannot be driven headlessly. |
| `[verified-by-code]` | Used once, on the TUI `/clear` item, to the same standard as `[audited]`: confirmed by reading the code rather than by driving the UI. |
| `[gap]` | A known GUI-parity gap — the behaviour is not in the CLI yet. |
| `[known fault]` | Confirmed to go wrong in the version named. It stays listed until a repair is tested. |

## Before you start

Run from the repo root after `source bin/activate-hermit && cargo build -p biorouter-cli`.
Binary: `./target/debug/biorouter`. Force the classic readline UI with
`BIOROUTER_CLI_CLASSIC=1`; the full-screen TUI is the default on a TTY.

## Launch modes and output formats

- [verified] `biorouter --version`, `biorouter --help`, every `<cmd> --help`.
- [audited] `biorouter session` → full-screen TUI (default on a TTY).
- [manual] `BIOROUTER_CLI_CLASSIC=1 biorouter session` → classic readline REPL.
- [verified] `biorouter run -t "<prompt>"` → headless prompting (one-shot).
- [manual] `echo "<prompt>" | biorouter run -i -` → instructions from stdin.
- [manual] `biorouter run -t "..." --output-format json` and `stream-json`.
- [verified] Non-TTY / piped invocation auto-falls back to the classic path.

## Interactive TUI

Run `biorouter session`, then work through the four groups below.

### Input and editing

- [audited] Type text; **blinking bar (I-beam) cursor** sits at the insertion point.
- [audited] **CJK / wide chars** (e.g. `你好世界`) keep the caret at the true end.
- [audited] `Ctrl+J` (or the key `BIOROUTER_CLI_NEWLINE_KEY` names) inserts a newline, and
  the footer and `/help` name that key; multi-line compose grows the input box (≤6 rows). A
  newline key on a letter the TUI already binds (A, B, C, D, O, V or X) stays `Ctrl+J`, with
  one note at start.
- [audited] A Ctrl or Alt chord the TUI does not bind (`Ctrl+U`, `Ctrl+W`, `Ctrl+E`,
  `Ctrl+R`) does nothing; it does not type its letter. AltGr characters on Windows still type.
- [verified] **Paste** of multi-line text inserts as one chunk and does **not**
  submit prematurely (bracketed paste; unit-tested). Line breaks sent as a lone CR
  (tmux `paste-buffer` without `-r`) stay line breaks.
- [audited] `←/→/Home/End` move by character; `Backspace` deletes by character.
- [audited] `↑/↓` recall input history (single-line buffer).
- [audited] Slash **ghost autofill**: typing `/co` dims in `mpact`; `Tab` accepts.
- [audited] `Enter` submits a non-empty buffer; empty Enter is a no-op.

### Layout and chrome

- [audited] Greeting shows the coral-brown `BIOROUTER` wordmark, tagline, and
  **working directory** line.
- [audited] **Two-line status**: line 1 = model · provider, then `🔒 Private` for a private
  chat (read at start and after each turn); line 2 = N skills · N extensions · N knowledge
  bases · context meter (right-aligned).
- [audited] **Context meter** updates after each turn; turns yellow at 85% or more (never red).
- [audited] ~2-row **gap** separates the response from the input box.
- [audited] Window starts compact and **grows downward** as the chat fills, then scrolls.
- [manual] Mouse wheel / PageUp / PageDown scroll the history; latest output stays visible.
- [manual] Terminal **resize** reflows without corruption.

### Turns, tools, and control

- [verified] Send a prompt → streaming response renders; **thinking spinner** on the input border.
- [verified] Tool calls render as a distinct **`▸ tool call`** badge (tool + namespace);
  arguments in plain text (no green).
- [manual] **Permission modal**: a tool needing approval shows a modal that opens on Deny;
  `↑/↓` + `Enter` pick Deny / Allow / Always allow / Cancel; `Esc`/`Ctrl+C` cancels.
- [verified] `Enter` alone never approves, in the TUI and the classic prompt, and a line finished
  before the question opens neither answers it nor moves its choice. `Up`, `h`, `k` or a typed "ok",
  then `Enter`, does not approve either (`tests/tool_approval_terminal.rs` for every card of the
  classic prompt and one TUI card at a real terminal, the unit tests of `session/tui/mod.rs` for
  every TUI card, with keys that arrive while a card is first drawn). Keys that still arrive when
  the question opens are a known fault of the [classic prompt](#classic-repl); the TUI takes no
  letters at a question.
- [verified] The list stops at both ends: `Up` pressed any number of times from Deny stays on Deny,
  and `Down` stays on the last answer (the same tests; `Up`, `Up`, `Enter` at a real terminal runs
  nothing and saves no permission).
- [verified] The same holds for the Biorouter Copilot question, with the same known fault in the
  classic prompt. Keys typed before the TUI's `/compact` question opens do not answer it either
  (unit tests of `session/mod.rs` for the classic prompt and of `session/tui/mod.rs` for the TUI;
  none of them starts Copilot). In the classic prompt `Esc` and `Ctrl+C` deny it, and `Ctrl+C` also
  reaches the process as the signal that stops a turn.
- [manual] On **Windows**, type "ok" and `Enter` a few times while a reply runs that ends in a tool
  approval, in the classic prompt, and stop before the reply ends: the question opens on Deny and
  still waits. No automated test covers there that keys typed ahead are dropped, because the
  terminal tests run on macOS and Linux only.
- [manual] **Ctrl-C mid-stream** cancels the in-flight response promptly (event-channel fix).
- [audited] Markdown rendering: headings, **bold**, `inline code`, bullets, code fences.
  A masked key such as `sk-fake-****real` keeps its asterisks.
- [audited] A failed tool's text shows without the `[tool_error …]` header written for the
  model; a declined or stopped call reads "You declined this tool call, so it did not run."
  (or its stopped form); an argument schema in a refusal is folded.
- [audited] A provider failure prints once: the "Ran into this error" reply, as plain text,
  with no second `error: provider_failure:` line.
- [audited] A modal is as tall as its prompt and options (capped at 26 rows), and says
  "PgUp/PgDn to read" only when the prompt scrolls.

### Slash commands in the TUI

- [audited] `/help`, `/?` → in-TUI command + navigation help (now lists `/compact`).
- [verified-by-code] `/clear` clears the **persisted** conversation + token counts +
  scrollback (no desync; shared `clear_conversation`).
- [manual] `/compact` → asks the classic REPL's question in a modal first (Compact or Keep;
  none in a decision chat), then condenses the conversation via a normal turn.
- [audited] `/exit`, `/quit` → leave; `Ctrl+C` on empty input quits.
- [audited] Other slash commands show a "use BIOROUTER_CLI_CLASSIC=1" note.
- [audited] `/bug` is listed in the `/` palette and `/help`, and is forwarded to the agent like
  the other shared commands (`shared_backend_commands_are_forwarded_including_effort` loops
  over `list_commands()`), so it never gets the classic-only note.
- [manual] `/bug <what went wrong>` with a live provider → the agent calls
  `platform__report_bug` with `action: "analyze"` first, then raises the **permission modal**
  for the report. The modal opens on the card's prompt; PageDown reaches the report's
  repository, title and body. **Deny** files nothing and says so.
- [audited] **Panic safety**: a render panic restores raw mode / alt screen / cursor
  (panic hook) — terminal is never left corrupted; `Tui::Drop` covers the error path.

## Classic REPL

Run `BIOROUTER_CLI_CLASSIC=1 biorouter session`.

- [manual] `/help`, `/t [light|dark|ansi]`, `/r`, `/mode <m>`, `/plan` … `/endplan`,
  `/compact`, `/clear`, `/workflow`, `/extension`, `/builtin`.
- [verified] The question whether to act on a plan opens on No, and a line finished while the plan
  was written does not answer it. `y` alone does not start the plan. The saved permission mode is
  Autonomous only while the plan is carried out, and goes back when that step ends, with an error
  or without (`tests/tool_approval_terminal.rs`).
- [verified] A tool call or a plan whose question would open while keys arrive without any pause is
  refused without asking, one line says why, and the chat goes on
  (`tests/tool_approval_terminal.rs`). The Biorouter Copilot question is refused the same way (unit
  test of `session/mod.rs`). These tests type one key that no question takes, so they say nothing
  about the next point.
- [known fault] In 1.96.1, keys that still arrive when a question opens can move the choice and
  confirm it, also with Allow: a line the person is still typing, or a large paste, which usually
  has short pauses. Measured on Linux on 2026-12-25 with a copy of the question code, for a plain
  tool call, Biorouter Copilot and the plan. The folder and settings questions use the same code.
  The [command reference](command-reference.md#keyboard-shortcuts) tells people not to type or
  paste there while a reply runs.
- [audited] `/bug` is in the completion list ahead of `/builtin`, so `/b` ghosts and
  Tab-completes to `/bug` and `/bui` still reaches `/builtin`; `/help` lists
  `/bug [description]`. `handle_slash_command("/bug x")` returns `None`, so the text goes to
  the agent rather than being parsed locally.
- [manual] `/bug <what went wrong>` with a live provider → the report's repository, title
  and body print between the card's prompt and the approval question. Answering no files
  nothing.
- [audited] Interrupt handling no longer panics on an empty last message.

## Models and provider config

Parity target: GUI settings → models/providers.

- [verified] `biorouter models current` — shows configured provider+model.
- [verified] `biorouter models providers` — lists providers + defaults.
- [verified] `biorouter models list <provider>` — known models; unknown → clear error.
- [manual] `biorouter models set --provider <p> --model <m>` — writes shared config.yaml.
- [manual] `biorouter configure` — interactive provider/key wizard.

## Knowledge bases

Parity target: GUI Knowledge view.

- [verified] `knowledge list` — visible (●) vs hidden (○) model, with a hint line.
- [verified] `knowledge active`, `knowledge active --set <id>`, `--clear`.
- [manual] `knowledge create <id> --name "<n>"` — creates + sets active when none.
- [verified] `knowledge hide <id>` / `knowledge unhide <id>` — controls agent visibility;
  unknown id → clear error.
- [verified] `knowledge query "<q>"` — live LLM answer over the active base (verified end-to-end).
- [manual] `knowledge ingest --url <u>` / `--file <p>` / `--text "<t>" [--focus ...]`.
- [manual] `knowledge lint [--fix]` — deterministic scan (verified clean) + optional autofix.
- [gap] No CLI for knowledge **graph**, **history/restore**, or **`.brkb` export/import**
  (GUI/server-only).

## Extensions

Parity target: GUI Extensions plus `.brxt` install.

- [verified] `extension list` — configured extensions with enabled/disabled dots.
- [manual] `extension install <file.brxt> [--env K=V] [--secret K=V] [--no-enable]`:
  extracts to `~/.config/biorouter/extensions/<name>`, runs **`uv sync --locked`** (plain
  `uv sync`, with a printed notice, when the bundle ships no `uv.lock`), registers a
  stdio extension that starts with `uv run --frozen`; missing `uv` → actionable error; missing file → clear error (verified).
- [manual] `extension remove <name> [--purge]`.
- [manual] In a session: `/extension <ENV=v cmd args>`, `/builtin <names>`.

## Skills

Parity target: GUI Skills plus `.zip` install.

- [verified] `skill list` — installed skills (incl. bundles).
- [verified] `skill install <file.zip> [--force]` — single skill **and** bundle layouts
  (verified install + remove round-trip); bad/missing zip → clear error.
- [verified] `skill remove <slug>`.

## Workflows

Parity target: GUI Workflows. The workflow builder is GUI-only.

- [verified] `workflow list` — local + GitHub workflows.
- [verified] `workflow install <file.json|yaml>` — validates + saves to the library;
  wrong extension → clear error.
- [manual] `workflow validate <name|path>`, `workflow deeplink <name>`, `workflow open <name>`.
- [manual] `biorouter run --workflow <name|path> [--explain]`.

## Scheduler

Parity target: GUI Schedules.

- [verified] `schedule list` (empty → "No scheduled jobs found"), `schedule cron-help`.
- [manual] `schedule add …`, `schedule run-now <id>`, `schedule sessions <id>`, `schedule remove <id>`.

## Sessions

- [manual] `session --resume` / `--name` / `--session-id`; `session list`, `session remove`,
  `session export`, `session diagnostics`.

## Miscellaneous commands

- [verified] `info`, `info --verbose` (product-name string corrected — see the bug log below).
- [verified] `completion <bash|zsh|fish|…>`.
- [manual] `project`, `projects` (interactive directory manager).
- [manual] `update [--canary]`, `web`, `term`, `mcp <server>`, `acp`.

## Error handling and robustness

Spot-checked:

- [verified] Unknown subcommand, missing files, unknown provider, missing `--kb`,
  wrong workflow extension → all produce clear, non-panicking errors (exit ≠ 0).

## Bugs found and fixed in this pass

1. `info` printed the wrong product name, and was corrected to read **"BioRouter"**.
   > **Note.** The incorrect string this item originally quoted was itself overwritten by a
   > later global product-name rename applied to this file, so the "before" value is no
   > longer recoverable from this document. Only the fix is on record.
2. TUI `/clear` only reset in-memory messages → now clears the **persisted** conversation
   + token counts (shared `CliSession::clear_conversation`), so the context meter and a
   reopened session stay correct.
3. TUI lost/delayed keystrokes (incl. mid-stream **Ctrl-C**) because multiple
   `EventStream::next()` futures raced across `select!` arms → a **single reader task now
   forwards events over an mpsc channel** (cancel-safe).
4. Multi-line **paste** fired line-by-line (premature submit) → **bracketed paste** enabled;
   pastes insert as one chunk.
5. No terminal restore on **panic** → installed a panic hook restoring raw mode / alt
   screen / cursor before the default hook.
6. Scroll height estimate counted chars, not display width → **wide (CJK) lines could clip**;
   now uses unicode width.
7. Tool-call permission **cancel** could desync the conversation → now drains the stream
   after cancelling.
8. Classic interrupt handler could **panic** on an empty last message → now a graceful warn.
9. `/compact` was unavailable in the TUI → now wired (sends the compaction trigger turn).

## Known GUI-parity gaps

These are future work, not defects:

- Image/file attachment (multimodal input) — GUI-only.
- Voice dictation: local dictation works in the terminal and the desktop alike, so it is not a
  GUI-only feature. Its manual checks per surface, including the interactive CLI (S9), SSH and
  containers (S10), noninteractive use (S11), CLI only servers (S8) and WSL (S19), are in the
  [dictation test checklist](../releases/dictation-test-checklist.md).
- Knowledge graph view, history/restore, `.brkb` export/import — server/GUI-only.
- First-class secrets-management command (keys only via `configure` / per-extension `--secret`).
- Tabs, chat groups and split panes, interactive MCP-UI resources, session-sharing tunnel,
  response-style settings — GUI-only.

## Related documentation

- [CLI command reference](command-reference.md) — the definition of every command and flag this checklist exercises.
- [Diverge behaviour checklist](../desktop-ui/diverge-behavior-checklist.md) — the equivalent manual verification script on the desktop UI side.
- [Llama Server model catalog QA checklist](../providers/llama-server/model-catalog-qa-checklist.md) — the per-model checklist for the bundled local-model provider.
- [Dictation test checklist](../releases/dictation-test-checklist.md): the manual pass for local dictation on every surface, the terminal ones included.
- [Managing sessions](../getting-started/managing-sessions.md) — background on the session storage the `session` items here exercise.
- [Extensions, skills, and MCP agents](../extensions/extensions-and-skills-guide.md) — what the `extension` and `skill` subcommands install and how the pieces relate.
