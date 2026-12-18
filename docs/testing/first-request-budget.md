# The first-request budget

> **What this is.** How Biorouter counts the first request each roster sends to its model (the system text and every tool, block by block, in tokens), how the counts are held to committed ceilings by equality, and how to change a ceiling on purpose.
> **Status:** Current. Added on 2026-12-17 (`e4b00b994`); ceilings for macOS, Linux and Windows since `f9ac83fe6`; the sixth roster, `desktop-copilot-not-allowed`, since `84af75815`.
> **Audience:** anyone who changes the system prompt, a capability's instructions, a tool description or what a chat is offered by default, and maintainers of `.github/workflows/rust.yml`.

Every chat sends its model the same opening: the system prompt and the schema of every tool it may call. That opening is paid for on every turn that is not cached, and it is what a small local model has to read before it can do anything. The first-request budget is a set of tests that capture that opening for six rosters, count it, and fail when any part of it changes size, so a sentence or a tool cannot be added without someone deciding to add it.

## What is measured

Three test binaries run the real code paths and record each roster's first request: the CLI and desktop binaries at a fake model on loopback (`FakeModel`, `crates/biorouter/tests/budget_support/mod.rs:743`), the subagent binary in a provider inside the test process that records the child's request (`RecordingProvider`, `crates/biorouter/tests/first_request_budget_subagent.rs:61`):

| Roster | Test | What it runs |
| --- | --- | --- |
| `cli-default` | `crates/biorouter-cli/tests/first_request_budget.rs:84` | the real `biorouter run` binary, in a fresh root, from a cleared environment, with the default configuration |
| `cli-code-execution-off` | `crates/biorouter-cli/tests/first_request_budget.rs:90` | the same, with Code Execution turned off in `config.yaml` |
| `cli-small-local` | `crates/biorouter-cli/tests/first_request_budget.rs:96` | the same, with `BIOROUTER_SYSTEM_PROMPT_VARIANT=small_local` |
| `desktop` | `crates/biorouter-server/tests/first_request_budget_desktop.rs` | the daemon set up as a desktop launch sets it up (the person's key, the three hosts, the privacy records), a chat opened with `/agent/start`, one `/reply` |
| `desktop-copilot-not-allowed` | the same test | a second chat in the same daemon, with Biorouter Copilot installed but not yet allowed by the person |
| `subagent` | `crates/biorouter/tests/first_request_budget_subagent.rs` | a chat in Completely Autonomous mode that delegates one task; the child's first request is the one counted |

The fourth binary, `crates/biorouter/tests/first_request_budget_checks.rs`, tests the counting itself: the block splitter, the comparison in both directions, the scrub, the shell text seam and the ceilings file. All four share `crates/biorouter/tests/budget_support/mod.rs`, which the three crates include by path.

A count depends on the OS family and on nothing else on the machine:

- The CLI rosters run the binary with `env_clear()` and pass through only `PATH`, `SystemRoot`, `WINDIR`, `TMP`, `TEMP` and `TMPDIR` (`PASSED_THROUGH`, `budget_support/mod.rs:40`), plus a home and platform folders under the scratch root and, on Unix, `SHELL=/bin/bash` (`home_environment`, `budget_support/mod.rs:874`).
- The two in-process binaries clear their own environment before `main` (`isolate_this_process`, `budget_support/mod.rs:850`), because a provider key in a developer's shell adds a provider to a tool description.
- The scratch folder is replaced with `<root>` and the prompt's date with `YYYY-MM-DD` (`Scrub`, `budget_support/mod.rs:114`). A date more than a day from today is prompt text and is left alone (`scrub_dates`, `budget_support/mod.rs:188`).
- Biorouter Copilot is offered only where it can work (see [Biorouter Copilot](../extensions/built-in/computer-controller.md#where-copilot-is-offered)), which would make the count depend on the machine. The CLI rosters point `BIOROUTER_COMPUTER_USE_DIR` at a folder that does not exist (`first_request_budget.rs:48`), so Copilot is hidden on every OS alike. The desktop and subagent binaries pin Copilot's answer with `computer_use::support::test_support::pin` (`first_request_budget_desktop.rs:95`, `first_request_budget_subagent.rs:209`), a hook compiled only into tests and crates whose dev-dependencies enable the `test-support` feature; no environment variable reaches it. `desktop` and `subagent` pin Copilot as offered. `desktop-copilot-not-allowed` pins it as installed but not yet allowed, the state of a first chat on a Mac before the person grants Accessibility and Screen Recording: Copilot offers no tool and its section is one sentence (`NOT_ALLOWED_YET`, `crates/biorouter-mcp/src/computer_use/support.rs:32`), so that sentence has a ceiling (the `capability computercontroller` block, 41 tokens), and a longer sentence or Copilot's 13 tools coming back fails the budget. The state exists only on macOS, but the pin measures it on every OS.

## How it is counted

`measure` (`budget_support/mod.rs:508`) counts with the o200k tokenizer Biorouter itself uses (`biorouter::token_counter`):

- The system text is split into named blocks (`split_blocks`, `budget_support/mod.rs:346`): `identity` (everything before `# Current Tool State`), `tool state`, one block per capability and per extension (`capability developer`, and `capability developer > Instructions` for each `### ` part), the template's own notes, then one block per `# ` and `## ` section of the rest of the prompt and one per top-level bullet, so a routing rule is its own block.
- Each tool is counted as the compact JSON of `{name, description, parameters}`.
- `total` is the system text plus every tool; `tools` is the sum of the tools; `tool_count` is how many there are.

The shell text is taken out of the Developer block before counting (`take_out_shell_text`, `budget_support/mod.rs:240`): the `shell:` fact line and the guidance for the shell it names (see [Developer](../extensions/built-in/developer.md#which-shell-runs-a-command)). That text depends on which shell a machine has, not on the OS family, so it is budgeted on its own for every kind of shell, on every OS, by `every_kind_of_shell_has_its_text_budgeted` (`first_request_budget_checks.rs:450`) against the `shell_guidance` table. A prompt that carries Developer's instructions but no fact line fails rather than being counted whole (`first_request_budget_checks.rs:273`).

## Equality, not a maximum

`compare` (`budget_support/mod.rs:595`) holds every number to its ceiling by equality:

- a count above its ceiling fails as growth ("grew by N");
- a count below it fails too ("fell by N: lower the ceiling to M"), so every cut is recorded on purpose and the room it made cannot be spent silently;
- a block or tool with no ceiling fails, and so does a ceiling with no block or tool.

The table of every block and tool, measured beside its ceiling, always prints (pass `-- --nocapture` to see it on a pass). On a failure the test prints the measured section for that roster and OS family and writes it under the build's test scratch as `first-request-budget/<roster>.<os>.json` (`check`, `budget_support/mod.rs:681`), ready to paste into the ceilings file. A test that captures two rosters, as the desktop test does, measures and prints both before it fails, so one run prints every section that needs committing (`check_each`, `budget_support/mod.rs:687`).

## The ceilings file

`crates/biorouter/tests/budget/first-request-ceilings.json` holds one section per roster and OS family (`macos`, `linux`, `windows`), each with `total`, `system`, `tools`, `tool_count`, `blocks` and `per_tool`, and the `shell_guidance` table, one ceiling per kind of shell. Ceilings are kept per OS family because Developer's instructions name the operating system and differ on Windows (no Unix command list). `the_ceilings_file_is_consistent` (`first_request_budget_checks.rs:350`) holds each section's tools to their sum and the total to system plus tools, and `every_roster_has_ceilings_for_each_os_its_tests_run_on` (`first_request_budget_checks.rs:425`) fails on any machine when a roster lacks a section for one of the three families.

The ceilings, in o200k tokens. The `desktop-copilot-not-allowed` sections were measured on macOS; the Linux and Windows ones are the `desktop` sections less the same Copilot entries (`capability computercontroller` 99 to 41, its `Instructions` block, the system prompt's Biorouter Copilot section and the 13 `computercontroller__*` tools), and dispatched run 50313503625, at `99cb6cdbf`, passed with them on all three operating systems. Since then the four rosters without a Copilot tool moved on Linux and Windows by the amounts measured on macOS: +71 at `b4d72cd4a` (dispatched run 50347152039, at `2363a9dd8`, passed on all three), -26 at `6c183cff8`, and -77 for `cli-small-local` alone at `a1e6e6e45`, when the small-local overlay lost its Copilot line. Then `cli-code-execution-off` alone grew by 19 on all three, in its `a2ui__describe_catalog` tool (105 to 124), when that tool's description began to say what a name not in the list gets: measured on macOS, and the same on Linux and Windows because the text names no operating system.

| Roster | OS | Total | System | Tools | Tool count |
| --- | --- | --- | --- | --- | --- |
| `cli-default` | macOS | 40,182 | 17,182 | 23,000 | 40 |
| `cli-default` | Linux | 40,181 | 17,181 | 23,000 | 40 |
| `cli-default` | Windows | 40,136 | 17,136 | 23,000 | 40 |
| `cli-small-local` | macOS | 40,525 | 17,525 | 23,000 | 40 |
| `cli-small-local` | Linux | 40,524 | 17,524 | 23,000 | 40 |
| `cli-small-local` | Windows | 40,479 | 17,479 | 23,000 | 40 |
| `cli-code-execution-off` | macOS | 57,433 | 16,477 | 40,956 | 96 |
| `cli-code-execution-off` | Linux | 57,432 | 16,476 | 40,956 | 96 |
| `cli-code-execution-off` | Windows | 57,387 | 16,431 | 40,956 | 96 |
| `desktop` | macOS | 52,575 | 21,224 | 31,351 | 79 |
| `desktop` | Linux | 52,574 | 21,223 | 31,351 | 79 |
| `desktop` | Windows | 52,528 | 21,177 | 31,351 | 79 |
| `desktop-copilot-not-allowed` | macOS | 48,661 | 19,979 | 28,682 | 66 |
| `desktop-copilot-not-allowed` | Linux | 48,660 | 19,978 | 28,682 | 66 |
| `desktop-copilot-not-allowed` | Windows | 48,614 | 19,932 | 28,682 | 66 |
| `subagent` | all three | 17,873 | 2,316 | 15,557 | 41 |

Where Biorouter Copilot offers no tool (the three CLI rosters and `desktop-copilot-not-allowed`), the `tool state` block is 123 tokens against 78 in `desktop`: the header carries one more sentence, which tells the model never to read or drive the screen, its windows or apps through the shell or a script (`crates/biorouter/src/prompts/system_tool_state.md:9`). Those 45 tokens were measured on macOS; the Linux and Windows sections move by the same amount, because the sentence names no operating system.

Linux is one token below macOS in each roster that carries Developer's full text, because the operating system's name, "linux", is one token fewer. Windows differs only in the Developer instructions block (552 against 598) and, for the two desktop rosters, one token in the models block. The tools and the tool counts are the same on the three operating systems.

The shell text ceilings are 119 for a Posix shell, 116 for another Unix shell, 195 for PowerShell 7, 208 for Windows PowerShell 5.1 and 170 for cmd.

When the budget was first committed (`e4b00b994`, macOS only), `cli-default` was 44,122 tokens and 51 tools, `cli-code-execution-off` 62,908 and 109, `desktop` 52,661 and 77, and `subagent` 16,473 and 39. Two changes in the same wave account for most of the tool counts: Copilot's 13 tools left the CLI rosters, where Copilot cannot work, and `shell` and `text_editor` joined the direct list in Code Execution mode, which added 2 tools to every roster that runs Code Execution, `desktop` and `subagent` included.

## Running it

```bash
cargo test --workspace --test first_request_budget --test first_request_budget_subagent \
  --test first_request_budget_desktop --test first_request_budget_checks --locked --no-fail-fast
```

The first run builds `biorouter` and `biorouterd`; the CLI rosters run the built binary. Each roster test is compared with the section for the OS family it runs on, so a run on a Mac checks only the macOS sections, and the self-checks in `first_request_budget_checks` check the whole file.

## Changing a ceiling

A change that moves the opening moves it on every OS that carries the text, so it needs a new section for each family the change touches:

1. Run the four binaries on your machine. The failing test prints the measured section; copy it over `rosters.<roster>.<os>` in the ceilings file. A cut goes in the same commit as the change that made it.
2. For a family you cannot run, label the pull request `ci:full` and push again, or dispatch the `Rust` workflow on the branch. The macOS and Windows test jobs then run the binaries and print the sections they measured; copy them verbatim. The Windows ceilings were made this way, from dispatched run 50267278042, and the Linux ones from run 50248481444.
3. If you changed the shell guidance, update the `shell_guidance` table from `every_kind_of_shell_has_its_text_budgeted`'s printed table, which is measured on any OS.

Say in the commit message which blocks moved and by how much. Growth needs a reason a reviewer can weigh.

## Where CI runs it

- **Linux, on every pull request:** the four binaries are ordinary integration binaries, so the `integration (ubuntu, N/3)` shards run them in the offline step. A Linux section that is out of date fails a pull request's required check.
- **macOS and Windows, on the full suite:** the step "cargo test (first-request budget)" in the macOS and Windows test jobs (`.github/workflows/rust.yml:1271` and `:1417`) runs only when `steps.suite.outputs.full == 'true'`: on `main`, nightly, on dispatch and on a pull request labelled `ci:full`.

That split is why a pull request that changes the prompt, an instruction or a tool description should carry `ci:full`: without it the Linux section is checked before the merge and the macOS and Windows sections only after it, on `main`. `every_os_with_ceilings_runs_the_budget_binaries_in_ci` (`first_request_budget_checks.rs:534`) reads `rust.yml` and fails when an OS family with ceilings is not run there: on Linux, when the offline step's exclusion table names a budget binary; on macOS and Windows, when their test job has no step naming each binary with `--test`. A new `tests/first_request_budget*.rs` is held by the same check the day it lands.

## Related documentation

- [Continuous integration: what runs when](continuous-integration.md): the jobs that run these binaries, and what `ci:full` adds.
- [Developer capability](../extensions/built-in/developer.md): the `shell:` fact line and shell guidance this budget counts apart.
- [Code Execution capability](../extensions/built-in/code-execution.md): which tools stay on the direct list, the largest part of the tools count.
- [Biorouter Copilot capability](../extensions/built-in/computer-controller.md): why Copilot's tools are on some rosters and not others.
- [Context engineering](../agent-loop/context-engineering.md): how Biorouter manages the rest of the context window.
