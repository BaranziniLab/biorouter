# The Multiplex playbook

> **What this is.** Advice for work that is done by many subagents in stages: when not to split, how to find the pieces, six worked examples, how to write a brief, how to check a stage, and when to stop.
> **Status:** Current.
> **Audience:** people who use Multiplex or write prompts, skills or workflows that split work, and developers who change Multiplex.

[Multiplex](multiplex.md) works on a large task in stages. Type `/multiplex` and the task, ask for it in words, or [switch it on](multiplex.md#how-to-start-it) for the chat. It runs one subagent per piece, waits for all of them, and counts what came back. It cannot tell whether the pieces were well chosen or the answers are true. This page is advice for that part. It has not been measured, so use it as a starting point.

## When not to split

- **You already know the few things to change.** Change them directly. If a mistake would be costly, have it read by a subagent that did not make it.
- **The rest is built on one piece.** Let one agent complete that piece, and split the work that comes after it.
- **Only the person can answer the open question.** If the answer decides whether the work is needed at all, ask before anything starts.
- **Steps that each need the one before.** Do them one after another.
- **Style is the open point.** Make one example, get the person's view of it, and only then make the other thirty.

## How to find the pieces

First settle four things: what counts as done, the full list of items, whether the request still holds, and which tool or machine the subagents would have to share. Make the list with a tool, from the folder, the table or the search result. A list written from memory leaves items out.

| Cut by | It fits | Watch for |
|---|---|---|
| File | Changes in many files | A file that no piece was given, so its change is lost. Assign each file to exactly one piece, also the files that several pieces read |
| Item | Many records, figures or papers | Items that are each right and do not fit together. Have one subagent compare them all |
| Question | A review or an analysis with separate questions | One slow question holds the whole stage |
| Independent view | An open design, a search for risks | Views that agree because they read the same text. Give each another starting point |
| Source | Databases, archives, sets of documents | The same finding from two sources. Merge before you count |
| Time | Logs, versions, long records | What crosses the border between two periods |

- Make a piece as large as one subagent can finish in its 25 actions. An action is one step, such as opening a few files or running one command. Group small items.
- If the parts must fit together, agree the shared names and formats before anyone builds.
- If all pieces use the same tool or file format, run one to the end first.

## Six worked examples

The sizes are examples. Where the pieces say "the chat", no subagent is needed.

### Software: a change across many files

| Stage | Pieces | Every piece returns |
|---|---|---|
| Look | One reader per part of the code | What is there, with paths, and what the plan gets wrong |
| Agree | The chat | Shared names, and one owner per file |
| Build | One per set of files | Files changed, tests run, what it could not do |
| Check | One or two reviewers who built nothing, on the joined version | Each finding with file, line and a way to see it fail |
| Repair | One per file with accepted findings | The fix, and a test that failed before it |

### Scientific software: a rewrite that must give the same results

| Stage | Pieces | Every piece returns |
|---|---|---|
| Record | One subagent runs the old program on a fixed set of cases | The inputs and the saved outputs |
| Build | One per module, with no file in common | The code, and its difference from the saved outputs |
| Check | One per question: same numbers, unusual inputs, documentation | Each difference, with the input that shows it |
| Whole | The chat runs every saved case on the joined program | Cases run, cases equal, cases not run |

### Data analysis: several questions on one data set

| Stage | Pieces | Every piece returns |
|---|---|---|
| Rules | The chat | Definitions, exclusions, and what counts as missing |
| Analyse | One per question | The number, the rows used, the path of the code |
| Recompute | One per result, from the raw data, without opening the first script | Its own number and its own code |
| Design | One subagent | Whether each test fits its question. Computing it again cannot show that |
| Wording | One reader of the text and its tables | Each sentence whose number, label or direction is wrong |

### Literature review: what is known about one question

| Stage | Pieces | Every piece returns |
|---|---|---|
| Search | One per angle or database | Records with an identifier, and why each fits |
| Merge | The chat | One numbered list without duplicates |
| Read | One per handful of papers | For each paper, the claim, where it stands in the paper, and its limits |
| Check | One other reader per handful, with the papers open | For each claim: holds, wrong with the correction, or not checked |
| Write | One writer, then one reader who looks for gaps | The text, then what it leaves out |

### Curation: a few hundred records to clean or label

| Stage | Pieces | Every piece returns |
|---|---|---|
| One item | One subagent takes one record to the end | The finished record, and the rules it needed |
| Work | One per group of records | A file with one row per record, its source and any doubt. In the answer, the counts and the doubtful ones |
| Check | One other subagent per group, against the source | For each record: right, wrong with the correction, or not checked |
| Join | The chat, which counts with a tool | Records in, records out, and the numbers of those that are missing |

### Open exploration: nobody knows yet what matters

| Stage | Pieces | Every piece returns |
|---|---|---|
| Views | One per starting point: the data, the code, the reports, earlier work | What it found, with evidence, and what it did not look at |
| Gaps | One subagent that reads all reports | What nobody looked at, and where two reports disagree |
| Follow | One per gap or surprising claim, never the one that raised it | Evidence for or against |
| Choose | The person | The direction for the next round |

## A brief that works

A subagent sees none of the conversation. A good brief says the goal, the piece, the paths, what to leave alone, the form of the answer, and what to write when something cannot be done:

```text
Goal: a review of how temperature changes the growth rate of yeast.
Your piece: papers 09 to 12 in /work/review/papers.csv. The full texts are in /work/review/pdf/.

For each paper, open the PDF and find the growth rate at each temperature. Give the page and the
table or sentence it comes from.

Write each paper to /work/review/out/paper-NN.csv as soon as it is done, one row per temperature:
temperature, growth rate, unit, page. Change no other file.

Answer with one line per paper: number, how many temperatures, page. If a paper cannot be opened
or gives no growth rate, write "not found" and the reason. Do not estimate.
```

Saving each paper at once means that a run that stops early loses one paper, not four. It also hands the work on: a subagent of a later stage sees none of these answers, so its brief names the files. If every brief shares a long text, put that in a file too.

## How a stage is checked

- **By somebody who did not make it, with the source open.** The maker repeats their own mistake.
- **With one question.** Note what this check would miss, and have another check look there.
- **By counting.** Compare the answers with the list. A missing answer is not a clean one: report it as not checked.
- **With a planted error.** Put one known mistake into a copy of a piece. If the check does not find it, the check proves nothing about the others.
- **Again after joining.** Parts that are right alone can still not fit.
- **By running it, where it can be run.** A checker held to `read_only` runs nothing, writes nothing and opens only plain text, not a PDF. Use it only where that is enough.
- **For a text, by two readers.** One compares every statement with its source. One reads it cold and says what is unclear. They find different faults.
- **By an attempt to disprove, for costly findings.** Ask for the corrected claim, not only for yes or no. Small findings do not need it.

## What usually goes wrong

| What happens | Guard |
|---|---|
| The request or the plan was wrong | The first stage compares it with what is there today |
| Items never reach a subagent | Tick off every item against the calls that were sent |
| Two subagents change one file | One owner per file, written before the start |
| Every piece fails for the same reason | Run one piece first |
| Values change while an answer is retyped | Results in files, joined by a command |
| A gap disappears in the summary | Name each missing piece in the final answer |
| A brief says "it" or "that file" | Full names and paths in every brief |
| A step fails because the computer is overloaded | Fewer heavy pieces at once, and a second run of the failed step by itself |
| The same fault is repaired twice | Group equal findings before the repair |
| The work grows | The brief says what to leave alone |

## Choosing models and effort

| Role | Model | Effort |
|---|---|---|
| Sort, extract, compare with a source | A light one | `quick`, or normal |
| Read and judge, build, repair | The chat's own | Normal |
| Design, the hardest piece, the last judgement | The strongest one | `deep` |
| Check | One of another company, if the chat's privacy allows it | Normal |

Do not save on the piece where an error would cost most. If a checker answers "unsure", ask a stronger model. Leave the model and the effort out when you have no reason to choose: the subagent then gets your default worker model or the chat's own, with normal effort.

## When to stop repairing

1. Decide before the first review which faults must be repaired, and what the result will be used for.
2. Plan two or three rounds. Reaching the last one does not mean that the work is right.
3. Repair only accepted findings. Small ones go on a list for later.
4. If two rounds of repair leave as many grave faults as before, stop repairing and rethink the approach. Often a decision is missing.
5. Let a fresh reader have the last look, not the one who repaired.
6. Say what is still open. "Two points not settled" is a good ending. "Done" with two hidden points is not.

## Related documentation

- [Multiplex](multiplex.md): how a stage runs, how runs can end, the limits and the code.
- [Subagents](subagents.md): presets, models and extensions for one subagent.
- [Orchestration phases](orchestration-phases.md): a declared plan with hand-offs and gates.
- [Decision models](decision-models.md): yes or no questions about many items, without a subagent for each.
- [Creating and sharing workflows](../workflows/creating-and-sharing-workflows.md): a good split, saved so that it can run again.
