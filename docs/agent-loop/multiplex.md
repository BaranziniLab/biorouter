# Multiplex: many subagents in stages

> **What this is.** The design of Multiplex, Biorouter's small harness for running many subagents in stages: how to start it, how a stage runs, how a run can end, the limits, and where the code is.
> **Status:** Current.
> **Audience:** people who use Multiplex, and developers who change it.

Multiplex lets a chat cut a large task into pieces that can be done apart, give each piece to its own subagent, and wait for all of them inside one turn. Biorouter adds every answer and one count of how each run ended, and the model starts the next stage or finishes. It is one short text for the model and one command that is sure to give it. How to cut a task well is in [the playbook](multiplex-playbook.md).

## How to start it

It is off, and starts only when you ask for it:

- **Type the command and the task**, wherever Biorouter takes [slash commands](../cli/command-reference.md#slash-commands). This always starts it:

  ```text
  /multiplex Check every page in docs/ against the code, and list what is wrong.
  ```

- **Ask for it in words**, such as "use Multiplex for this". The model then loads the steps, which needs the Skills capability. The command works without it.

Every model is told not to start Multiplex by itself, however large a task is, so a chat behaves the same whichever model it uses.

**Switch it on** to have the model use it for large tasks without being asked. The switch is under **Effort** in the composer's model menu. It holds for that chat. A new chat starts with it off, unless Settings has it on. The same switch is under Built-in contexts in the composer's Skills list. Before the first message that list sets the default instead, as **Settings → Advanced → Contexts** does: it holds for every chat that has not set its own. While it is on, the steps go to the model beside your message, and it still does small tasks directly.

With the command, the steps and your task go to the model in one message, with any quoted text, and a [compaction](compaction-preservation-marker.md) keeps that message. Pictures go beside it, and a compaction may summarize them. Steps that the model loaded because you asked in words are an ordinary tool result, which a compaction may summarize.

- **Ordinary [subagents](subagents.md#how-to-use-subagents) need no command.** Ask for them in words, or let the model decide.
- **When the command cannot run, it says why and asks no model.** It needs a task, the Autonomous approval mode and at least one extension switched on. It does not work in an application with its own worker agents, a Crew chat, a subagent's own chat, a chat whose model is a decision model, or one where Workspace Control's tool list leaves subagents out. In such a chat the switch changes nothing.

## How one stage runs

1. The model looks first. It settles what counts as done, says in a line which stages it plans, and lists every piece of the next one.
2. It starts one subagent per piece, all in one message, with the piece's name in `role` and the brief in `instructions`. Only one of them may change a given file.
3. It ends its reply. The chat shows "Waiting for 12 subagents this chat started (…)" and the turn stays open. Waiting costs no model call.
4. Biorouter adds each answer when it is ready, and one count after the last:

   ```text
   12 subagents: 10 answered (paper 01, …), 1 incomplete (paper 07), 1 error (paper 11).
   Start each unfinished one again. Make it smaller if a limit stopped it. Skip it if
   another has done its piece. Go on with the user's task: a piece an answer left undone, the
   next stage, or your final answer. No subagent is running now, so a reply that starts none
   ends your work.
   ```

5. The model goes on in the same turn. It compares the answers with its list, starts a piece again that failed or came back undone, for as long as each run gets further and up to five runs, and has other subagents check the result. Then it starts the next stage, or answers.

Steps 1, 2 and 5 are what Multiplex asks of the model. The rest Biorouter does for every subagent, with or without Multiplex: it waits after the reply, adds each answer, and counts what is missing. It also refuses a call whose work would be lost, such as one with a field that does not exist. When a coding agent ends its reply on a call it only wrote as text, Biorouter tells it that nothing ran.

What a message, Stop or a limit does during the wait, and how a long answer is shortened, is in [How the answers come back](subagents.md#how-the-answers-come-back). A restart of Biorouter ends the wait, and the answers that had not come are not added.

## How a run can end

| In the count | What happened | What the model is asked to do |
|---|---|---|
| answered | It ended by itself. That does not say the piece is done: the answer may name a part that is not | Read the answer, and go on with what it left undone |
| incomplete | A limit stopped it, or it ended without a closing answer. What it had is kept | Start it again, and smaller |
| error | It failed, or gave no sign of work for too long | Start it again |
| failed again | A piece with the same name had already ended unfinished earlier in this turn, and none has answered since | Start it once more only if it got further. Otherwise report it as not done |
| blocked | It returned a question | Answer it in a new call, or ask the user |
| stopped | It was stopped: by a person, a monitor, or the chat's agent | Leave it, unless the user asks for it |

The count is Biorouter's own message, so it holds the titles the chat gave and no word of a subagent. A run stopped between two of your messages is not in it: the model is told of that run once, when your next message arrives. To see why a run ended, open the subagent from the chat summary. A piece that no count names and that is not still running may never have started, so look for a refused call.

## Models, checks and phases

Each piece can have its own [model](subagents.md#model-control), [effort](multiplex-playbook.md#choosing-models-and-effort) and [preset](subagents.md#presets-a-reviewer-an-allowlist-a-verifier), and needs none of them. The [privacy rules for a subagent's model](subagents.md#a-child-cannot-change-the-privacy-tier) hold for every piece.

Multiplex needs no [decision model](decision-models.md): other subagents do the checking. In a chat that has a decision model it may use, the `subagent` tool also offers `monitors`, yes or no questions that watch a subagent. It needs no [orchestration plan](orchestration-phases.md) either. In a chat with a plan, each stage can be one of its phases.

## Limits

| Limit | Default | Setting |
|---|---|---|
| Subagents running at once | 8 | `BIOROUTER_SUBAGENT_MAX_CONCURRENT` |
| Waiting in the queue | 56 | `BIOROUTER_SUBAGENT_MAX_PENDING` |
| Running and queued together | 64 | `BIOROUTER_SUBAGENT_MAX_INFLIGHT` |
| Actions per subagent: replies of its model, each with any number of tool calls | 25 | `BIOROUTER_SUBAGENT_MAX_TURNS` |
| Silence before a run is stopped | 65 minutes | Follows `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` |
| One answer in the chat | About 15,000 bytes, and less (never under about 1,000) when the answers of a stage would not fit together | None |

- A whole run has no time limit. The limit on silence is longer when an extension or a coding agent allows longer calls. There is none when approval cards wait for ever (`BIOROUTER_CONFIRMATION_TIMEOUT_SECS=0`), or for a model on this computer, which may serve one chat at a time.
- A call past 64 is refused before anything starts, and the refusal says what to do. To allow more, raise both `BIOROUTER_SUBAGENT_MAX_INFLIGHT` and `BIOROUTER_SUBAGENT_MAX_PENDING`: a subagent that finds the queue full ends as an error.

## What was measured

Ten scored tasks ran on Claude Haiku 5.5, Claude Sonnet 5.6, GPT-6 Luna and GPT-6.2 Sol, on December 31, 2026 and January 1, 2027: on the program before this design, with it, and with `/multiplex`. Points are the mean of the four models, with one to three runs per model and task, and up to six for Sol in the last row. The prompts of all but one task ask for subagents in words.

| Task | Before | With this design | With `/multiplex` |
|---|---|---|---|
| Five small tasks: code, analysis, literature, curation, logs (56 points) | 55.7 | 55.9 | 55.1 |
| Six values and their sentences from 35 reports (210) | 192.5 | 207.3 | 203.6 |
| An audit of many small files (14) | 12.9 | 13.2 | 13.2 |
| Pieces too long for one subagent's limit (12) | 10.5 | 10.2 | 10.3 |
| A task that needs no subagents (12) | 11.5 | 12.0 | 12.0 |
| Five chains of slow steps (5) | 5.0, two models | 5.0 | 5.0 |

- **The points show no clear difference.** The 192.5 comes from one Luna run that wrote no file, and the seven other runs of that cell scored 210. All these tasks fit into one chat. Work that lasts for hours, which Multiplex is for, was not measured.
- **A parent watches less.** In the small tasks it looked at its running subagents 27 times before, 4 times with this design, and hardly ever with `/multiplex`.
- **It takes longer.** The small tasks took 10.0 minutes together before, 13.0 with this design and 17.4 with `/multiplex`, with 24, 30 and 49 subagents. The task that needs no subagents took 1.4 minutes, and 5.0 with `/multiplex`. So do not use it for small work. The load of the computer varied, so the minutes are rough.
- **The main chat is not always smaller.** With `/multiplex` it read 929,000 tokens instead of 1,079,000 for the reports and 513,000 instead of 629,000 in the audit, but 1,045,000 instead of 769,000 with the pieces too long for one subagent.
- **Small models vary.** With `/multiplex`, Luna got 208, 166 and 210 of 210 points for the reports, and Haiku 196, 193 and 210. With the pieces too long for one subagent, Luna also made up numbers, more often than without it.

The runs used several builds of this design. After them the steps lost one sentence, which asked to keep dependent steps in one piece. With it, Sol finished all five chains in 6 of 11 runs with `/multiplex`, and without it in 5 of 6. Both are few runs. In the last column, only the chains ran on the final steps. Haiku and Sonnet then repeated two tasks on them with `/multiplex`, two runs each: 210 of 210 in all four runs for the reports, and 12, 12, 12 and 9 of 12 for the pieces too long for one subagent. Two runs that a provider's usage limit cut off are left out. No Gemini model was tried.

## What was left out on purpose

- **A list of tasks in one call, a declared stage, a check field.** One message starts all pieces. A stage is whatever is out when the reply ends, and a check is one more stage.
- **Automatic retries, votes and resuming.** The model sees the gap and decides.
- **Subagents of subagents, worktrees, a script language.** Stages and one owner per file do that work.
- **A fixed answer form.** The brief asks for it. A [subworkflow](../workflows/subworkflows.md) can enforce a schema.

## Code and tests

| Path, under `crates/biorouter/` | What it holds |
|---|---|
| `src/agents/builtin_skills/multiplex/SKILL.md` | The steps |
| `src/agents/execute_commands.rs` | The command, what it says when it cannot run (`handle_multiplex_command`, `why_no_subagents`), and the steps that go beside a message while the switch is on (`multiplex_part`) |
| `src/agents/skills_extension.rs` | The Context (`MULTIPLEX`), its default (`is_context_off`), and what the model is told while it is off (`MULTIPLEX_WHEN_ASKED`) and on (`multiplex_while_on`) |
| `src/agents/subagent_tool.rs` | What every chat that can delegate is told about it (`build_tool_description`), and the fields of a call (`create_subagent_tool`) |
| `src/decision/monitor.rs` | Whether a chat has a decision model it may use, and so is offered `monitors` (`usable_in`) |
| `src/agents/subagent_stage.rs` | How much room the answers get, the shortening, the count and its advice (`ENDS`, `Stage::note`). Its tests are in `subagent_stage_tests.rs` |
| `src/prompts/subagent_system.md` | What a subagent is told about its own work |
| `src/agents/agent.rs` | The wait (`hand_over_supervision`), and when a chat may delegate at all (`subagents_enabled`) |
| `src/agents/subagent_handler.rs` | One run, the limit on silence, how a run ends. Its tests are in `subagent_handler_ending_tests.rs` |
| `tests/multiplex_command.rs` | The command on a scripted model: what the model gets, when it does not run, and which chats are told of Multiplex |
| `tests/subagent_delegation.rs` | Whole turns on a scripted model: a stage of twelve, a message and Stop during the wait, a full queue |

```bash
cargo test -p biorouter --lib -- subagent multiplex
cargo test -p biorouter --test multiplex_command
cargo test -p biorouter --test subagent_delegation
```

## Changing it without making it big

- To change the steps, edit `SKILL.md`: the command sends its text as it stands, and `loadSkill` returns the same. A test holds their order (`the_multiplex_context_teaches_the_stages`).
- A text for the model is short and names no kind of task. Take a sentence out before you put one in. Advice that is not true for every kind of work belongs in the playbook.
- The spawn tool's text goes with every request of a chat that can delegate, so it says nothing about stages. After a change, check the [first request budget](../testing/first-request-budget.md).
- Keep a subagent's words out of the count, because the model trusts the count.
- A new way for a run to end starts at `SubagentStatus` in `subagent_result.rs`, or at `how_it_ended`. Give it a row in `ENDS` with its advice, and in the table above: a word without a row is in the total and never named. The desktop has its own list in `transcript/subagentResult.ts`.
- A new wait in the reply loop goes in a boxed future, as its neighbours do, or it grows the stack of every turn.
- Try a change on real models of more than one maker, with tasks that split, several runs each, and read what they did. One run proves little.
- Keep the fields of the call small. Codex leaves out the description of every field when a tool's fields take more than 5,000 bytes, so its models then see only names and allowed values. A test holds the size (`the_fields_stay_small_enough_for_codex_to_show_their_descriptions`).
- A model may see nothing but the list of values, so let the list speak. Put the harmless value first, and name the ordinary one: with only `quick` and `deep` offered, a small model chose `deep` for 36 of 74 subagents, and with `normal` in the list for 5 of 72.
- Refuse a mistake that the program can see, before anything starts, and say what to do instead. A small model wrote the piece itself into a field that does not exist, and its subagents asked which piece was theirs. Another started 35 subagents without tools (`no_tools`) that each had a file to read. It had read what `no_tools` means.

## Related documentation

- [The Multiplex playbook](multiplex-playbook.md): how to cut a task, write a brief, check a stage and stop.
- [Subagents](subagents.md): the guide for people who ask for subagents, watch them and stop them.
- [Workspace control tools](workspace-control-tools.md#subagent): every field of the spawn call.
- [Orchestration phases](orchestration-phases.md): a declared plan with hand-offs and gates.
- [Steering a running turn](steering-a-running-turn.md): what happens to a message sent during the wait.
