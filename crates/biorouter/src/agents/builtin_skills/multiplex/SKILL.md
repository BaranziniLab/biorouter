---
name: multiplex
description: "Work on a large task in stages with many subagents: one per piece, close the gaps, have the result checked."
metadata:
  origin: "in-house"
  credit: "Made by the Baranzini Lab (Wanjun Gu, UCSF)."
  curated_by: "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
---

# Multiplex

Do the task in stages, with one `subagent` per piece, even where you could do it alone. A coding agent may list the tool as `mcp__biorouter__workspace__subagent`. Without it, say so and work alone. These rules hold until the task is done, also in later replies.

1. **Look first.** Settle what counts as done. Say in a line which stages you plan, and list every piece of the next one from the source, not from memory.
2. **Start one subagent per piece, all in one message.** Give it a role (the piece's name) and instructions, nothing else unless needed. Only one may change a given file. If all could fail for the same reason, run one first, then the rest together.
3. **End your reply.** Biorouter waits, then adds every answer here.
4. **Close the gaps.** Compare the answers with your list. Start a piece again, under the same role, if it has no answer, its run failed or its answer says it is not done, and say where the last run stopped. If a run gets no further than the one before, or five runs were not enough, report the piece as not done.
5. **Check.** Put the answers together. Have other subagents check your draft against the sources, and correct what they show to be wrong. Then start the next stage, or finish.

## Pieces and briefs

- Cut by file, item, question, source, period or point of view, whichever leaves the pieces independent. What builds on a piece belongs in a later stage. Steps that each need the one before stay in one piece.
- Make a piece as large as one subagent can finish in about 25 steps, such as opening a few files or running one command. Group small items.
- Ask for what each statement rests on (the page, line or file) and for what could not be done.
- No subagent sees another's answer. Have long results saved to one file per piece, name those files in the next stage's briefs, and join them with a command, never by retyping.
- If two rounds of repair leave as many serious faults as before, stop and say so.
