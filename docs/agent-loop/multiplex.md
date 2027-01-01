# Multiplex: many subagents in stages

> **What this is.** The design of Multiplex, Biorouter's small harness for running many subagents in stages: what one stage does, what the model is told, how a run can end, the limits, and where the code is.
> **Status:** Current.
> **Audience:** people who want to know what happens in a staged run, and developers who change it.

Multiplex lets a chat cut a large task into pieces, give each piece to its own subagent, and wait for all of them inside one turn. Biorouter then adds every answer with a count of what is missing, and the model starts the next stage or finishes. It adds no tool, setting, card or storage. How to cut a task well is in [the playbook](multiplex-playbook.md).

## How one stage runs

1. The model looks first, says in a line which stages it plans, and lists every piece of the next one.
2. It starts one subagent per piece, all in one message, with the piece's name in `role`.
3. It ends its reply. The chat shows "Waiting for 12 subagents this chat started (…)" and the turn stays open. Waiting costs no model call and no tool call.
4. Biorouter adds each answer when it is ready, and one count after the last:

   ```text
   12 subagents: 10 answered (paper 01, …), 1 incomplete (paper 07), 1 error (paper 11).
   Start each unfinished one again, once. Make it smaller if a limit stopped it. Skip it if
   another has done its piece. Go on with the user's task: a piece an answer left undone, the
   next stage, or your final answer.
   ```

5. The model goes on in the same turn: it starts a piece again that failed or came back undone, has the results checked, starts the next stage, or answers.

Nobody has to be at the keyboard, so a scheduled run works the same way. A message sent during the wait is answered in the same turn, and the remaining answers still come. Stop ends the wait and the subagents.

Each answer may take about 15,000 bytes, and less when the answers of a stage would not fit together in the model's window (never under about 1,000). A longer one is shortened, and it ends with the call that returns it whole.

## What the model is told

| Text | Where it lives, under `crates/biorouter/src/` |
|---|---|
| When to delegate, the steps of a stage, the queue | `build_tool_description` in `agents/subagent_tool.rs` |
| The fields of a spawn | `create_subagent_tool` in the same file |
| The count, and the advice for each ending | `ENDS` and `Stage::note` in `agents/subagent_stage.rs` |
| What a subagent is told about its own work | `prompts/subagent_system.md` |

The tool's description names Multiplex, so a person can ask for it by name. The count is Biorouter's own message, so it holds only titles the chat gave, and no word of a subagent.

## How a run can end

| In the count | What happened | What the model is asked to do |
|---|---|---|
| answered | It ended by itself. That does not say the piece is done: the answer may name a part that is not | Read the answer, and start what is left again once |
| incomplete | A limit stopped it. Its last words are kept | Start it again once, and smaller |
| error | It failed, or gave no sign of work for too long | Start it again once |
| failed again | A piece with the same name had already ended unfinished earlier in this turn | Report it as not done |
| blocked | It returned a question | Answer it in a new call, or ask the user |
| stopped | It was stopped: by a person, a monitor, or the chat's agent | Leave it, unless the user asks for it |

A run that was stopped before the reply began is not counted. It stays in its own chat.

## Models, effort, checks and phases

Every part below is optional.

| Part | How to use it | Without it |
|---|---|---|
| Model | `settings.provider` and `settings.model`, per piece | The [default worker model](subagents.md#model-control), or the chat's own |
| Effort | `settings.effort`: `quick` halves the action limit, `deep` doubles it | Normal effort |
| Preset | Only to hold a subagent back: `read_only` opens and reads and runs no command, `no_tools` has only the text it is given | The subagent has what the chat has |
| Decision models | Monitors on a subagent, or a gate on a phase | Another subagent does the checking |
| Phases | Each stage is a phase of an [orchestration plan](orchestration-phases.md) | The stages are only said in the chat |

The [privacy rules for a subagent's model](subagents.md#a-child-cannot-change-the-privacy-tier) hold for every piece.

## Limits

| Limit | Default | Setting |
|---|---|---|
| Subagents running at once | 8 | `BIOROUTER_SUBAGENT_MAX_CONCURRENT` |
| Waiting in the queue | 56 | `BIOROUTER_SUBAGENT_MAX_PENDING` |
| Running and queued together | 64 | `BIOROUTER_SUBAGENT_MAX_INFLIGHT` |
| Actions per subagent | 25 | `BIOROUTER_SUBAGENT_MAX_TURNS` |
| Silence before a run is stopped | 65 minutes | Follows `BIOROUTER_CONFIRMATION_TIMEOUT_SECS` |
| One answer in the chat | About 15,000 bytes | None |

- A whole run has no time limit. The limit on silence leaves room for an approval card and the call after it, so it is longer when an extension or a coding agent allows longer calls. It does not exist when approval cards wait for ever (`BIOROUTER_CONFIRMATION_TIMEOUT_SECS=0`), or for a model on this computer, which may serve one chat at a time.
- A spawn past 64 is refused before anything starts, and the refusal says what to do. To allow more, raise the queue limit too: a subagent that finds the queue full ends as an error.
- Subagents run only in Completely Autonomous mode, and cannot start subagents of their own.

## What was left out on purpose

- **A list of tasks in one call.** One call per piece, all in one message, already starts them together.
- **A declared stage, or a check field.** A stage is whatever is out when the reply ends. A check is one more stage.
- **Automatic retries, votes and resuming.** The model sees the gap and decides.
- **Nested subagents, worktrees and a script language.** Stages and one owner per file are used instead.
- **A fixed answer form.** The brief asks for the form that fits the piece. A [subworkflow](../workflows/subworkflows.md) can enforce a schema.

## Code and tests

| Path, under `crates/biorouter/` | What it holds |
|---|---|
| `src/agents/subagent_stage.rs` | The room, the shortening and the count |
| `src/agents/agent.rs` | The wait, at `hand_over_supervision` |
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
- A new way for a run to end needs a row in `ENDS`, its advice and a test.
- Box a new wait in the loop, as its neighbours are, or its state grows every turn's stack.
- Try a change on a real model with a task that splits, and read what it did.

## Related documentation

- [The Multiplex playbook](multiplex-playbook.md): how to cut a task, write a brief, check a stage and stop.
- [Subagents](subagents.md): the guide for people who ask for subagents, watch them and stop them.
- [Workspace control tools](workspace-control-tools.md#subagent): every field of the spawn call.
- [Orchestration phases](orchestration-phases.md): a declared plan with hand-offs and gates.
- [Steering a running turn](steering-a-running-turn.md): what happens to a message sent during the wait.
