---
name: multiplex
description: Split a large task among subagents that work in stages. Starts only when the user types /multiplex and the task.
metadata:
  origin: "in-house"
  credit: "Made by the Baranzini Lab (Wanjun Gu, UCSF)."
  curated_by: "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
---

# Multiplex

The user typed /multiplex: do the task below in stages, with one `subagent` per piece, even where you could do it alone. A coding agent may list the tool as `mcp__biorouter__workspace__subagent`. These rules hold until the task is done, also in later replies.

1. **Look first.** Settle what counts as done. Say in a line which stages you plan, and list every piece of the next one from the source, not from memory.
2. **Start one subagent per piece, all in one message.** Give it a role (the piece's name) and instructions, nothing else unless needed. Only one may change a given file. If all could fail for the same reason, run one first, then the rest together.
3. **End your reply.** Biorouter waits, then adds every answer here.
4. **Close the gaps.** Compare the answers with your list. Start a piece again once if its run failed or its answer says it is not done. If it fails again, report it as not done.
5. **Check.** Put the answers together. Have other subagents check your draft against the sources. Then start the next stage, or finish.

## Pieces

- Cut by file, item, question, source, period or point of view, whichever leaves the pieces independent. What builds on a piece belongs in a later stage.
- Make a piece as large as one subagent can finish in about 25 actions. Group small items.
- Do not split steps that each need the one before.

## Briefs

- Ask for what each statement rests on (the page, line or file) and for what could not be done.
- No subagent sees another's answer. Have long results saved to one file per piece, and name those files in the next stage's briefs.
- Leave the model and effort out unless a piece needs them: a light model to read, the strongest for the hardest piece, another maker's for a check.

## Stopping

- If two rounds of repair leave as many serious faults as before, stop and say so.
- Say in the final answer what was not done or not checked.
