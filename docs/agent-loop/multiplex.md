# Multiplex: many subagents in stages

> **What this is.** The design of Multiplex, Biorouter's small harness for running many subagents in stages: what one stage does, what the model is told, how a run can end, the limits, and where the code is.
> **Status:** Current.
> **Audience:** people who want to know what happens in a staged run, and developers who change it.

Multiplex lets a chat cut a large task into pieces that can be done apart, give each piece to its own subagent, and wait for all of them inside one turn. Biorouter then adds every answer and one count of how each run ended, and the model starts the next stage or finishes. It uses the subagents that were there before, and adds no tool, setting or card. How to cut a task well is in [the playbook](multiplex-playbook.md).

Ask for it by name, for example "Multiplex a check of every page in docs/". The model may also decide by itself to split a task. [Subagents](subagents.md#how-to-use-subagents) run only in Completely Autonomous mode, and not in a chat on a Gemini model.

## How one stage runs

1. The model looks first, says in a line which stages it plans, and lists every piece of the next one.
2. It starts one subagent per piece, all in one message, with the piece's name in `role` and the brief in `instructions`. The other fields stay out unless the piece needs them.
3. It ends its reply. The chat shows "Waiting for 12 subagents this chat started (…)" and the turn stays open. Waiting costs no model call.
4. Biorouter adds each answer when it is ready, and one count after the last:

   ```text
   12 subagents: 10 answered (paper 01, …), 1 incomplete (paper 07), 1 error (paper 11).
   Start each unfinished one again, once. Make it smaller if a limit stopped it. Skip it if
   another has done its piece. Go on with the user's task: a piece an answer left undone, the
   next stage, or your final answer. No subagent is running now, so a reply that starts none
   ends your work.
   ```

5. The model goes on in the same turn: it starts a piece again that failed or came back undone, has the results checked, starts the next stage, or answers.

- **Nobody has to be at the keyboard.** A scheduled run works the same way.
- **A message sent during the wait** is answered in the same turn, and the remaining answers still come. The terminal chat keeps the message until the turn ends.
- **Stop** ends the wait and the subagents.
- **When a limit of the chat itself ends the turn**, the answers are still added, but nothing uses them until you send a message.
- **A restart of Biorouter** ends the wait, and the answers that had not come are not added.
- **A long answer** is shortened, and it ends with the tool call that reads it whole. Each answer may take about 15,000 bytes, and less (never under about 1,000) when the answers of a stage would not fit together in the model's window.

## How a run can end

| In the count | What happened | What the model is asked to do |
|---|---|---|
| answered | It ended by itself. That does not say the piece is done: the answer may name a part that is not | Read the answer, and start what is left again once |
| incomplete | A limit stopped it, or it ended without a closing answer. What it had is kept | Start it again once, and smaller |
| error | It failed, or gave no sign of work for too long | Start it again once |
| failed again | A piece with the same name had already ended unfinished earlier in this turn, and none has answered since | Report it as not done |
| blocked | It returned a question | Answer it in a new call, or ask the user |
| stopped | It was stopped: by a person, a monitor, or the chat's agent | Leave it, unless the user asks for it |

The count is Biorouter's own message, so it holds the titles the chat gave and no word of a subagent. A run stopped between two of your messages is not in it: the model is told of that run once, when your next message arrives. To see why a run ended, open the subagent from the chat summary. A piece that no count names and that is not still running may never have started, so look for a refused call.

## Models, effort, checks and phases

Every part below is optional.

| Part | How to use it | Without it |
|---|---|---|
| Model | `settings.provider` and `settings.model`, per piece | The [default worker model](subagents.md#model-control), or the chat's own |
| Effort | `settings.effort`: `quick` halves the action limit. `deep` doubles it and takes several times as long | Normal effort |
| Preset | Only to hold a subagent back: `read_only` opens plain text (no PDF or Office file), and cannot write or run a command. `no_tools` has only the text it is given | The subagent has what the chat has |
| [Decision models](decision-models.md) | A yes or no question that watches a subagent (a monitor) or decides whether a phase is done (a gate) | Another subagent does the checking |
| Phases | Each stage is a phase of an [orchestration plan](orchestration-phases.md) | The stages are only said in the chat |

The [privacy rules for a subagent's model](subagents.md#a-child-cannot-change-the-privacy-tier) hold for every piece.

## Limits

| Limit | Default | Setting |
|---|---|---|
| Subagents running at once | 8 | `BIOROUTER_SUBAGENT_MAX_CONCURRENT` |
| Waiting in the queue | 56 | `BIOROUTER_SUBAGENT_MAX_PENDING` |
| Running and queued together | 64 | `BIOROUTER_SUBAGENT_MAX_INFLIGHT` |
| Actions per subagent: replies of its model, each with any number of tool calls | 25 | `BIOROUTER_SUBAGENT_MAX_TURNS` |
| Silence before a run is stopped | 65 minutes | Follows `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` |
| One answer in the chat | About 15,000 bytes | None |

- A whole run has no time limit. The limit on silence is longer when an extension or a coding agent allows longer calls. There is none when approval cards wait for ever (`BIOROUTER_CONFIRMATION_TIMEOUT_SECS=0`), or for a model on this computer, which may serve one chat at a time.
- A call past 64 is refused before anything starts, and the refusal says what to do. To allow more, raise both `BIOROUTER_SUBAGENT_MAX_INFLIGHT` and `BIOROUTER_SUBAGENT_MAX_PENDING`: a subagent that finds the queue full ends as an error.
- A subagent cannot start subagents of its own.

## What was left out on purpose

- **A list of tasks in one call.** One call per piece, all in one message, already starts them together.
- **A declared stage, or a check field.** A stage is whatever is out when the reply ends. A check is one more stage.
- **Automatic retries, votes and resuming.** The model sees the gap and decides.
- **Nested subagents, worktrees and a script language.** Stages and one owner per file are used instead.
- **A fixed answer form.** The brief asks for the form that fits the piece. A [subworkflow](../workflows/subworkflows.md) can enforce a schema.

## Code and tests

| Path, under `crates/biorouter/` | What it holds |
|---|---|
| `src/agents/subagent_tool.rs` | What the model is told about delegating and about the stages (`build_tool_description`), and the fields of a call (`create_subagent_tool`) |
| `src/agents/subagent_stage.rs` | How much room the answers get, the shortening, the count and its advice (`ENDS`, `Stage::note`) |
| `src/prompts/subagent_system.md` | What a subagent is told about its own work |
| `src/agents/agent.rs` | The wait (`hand_over_supervision`), and when a chat may delegate at all (`subagents_enabled`) |
| `src/agents/subagent_handler.rs` | One run, the limit on silence, how a run ends |
| `src/agents/subagent_stage_tests.rs`, `subagent_handler_ending_tests.rs` | What is added and counted, and how each run ends |
| `tests/subagent_delegation.rs` | Whole turns on a scripted model: a stage of twelve, a message and Stop during the wait, a full queue |

```bash
cargo test -p biorouter --lib -- subagent
cargo test -p biorouter --test subagent_delegation
```

## Changing it without making it big

- The spawn tool's text is sent with every request of a chat that can delegate. Take a sentence out before you put one in, and check the [first request budget](../testing/first-request-budget.md).
- Advice that is not true for every kind of work belongs in the playbook.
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
