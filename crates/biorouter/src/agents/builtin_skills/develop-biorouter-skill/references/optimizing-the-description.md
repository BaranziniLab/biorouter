# Optimizing the description

Do this once the body works; a description tuned for a body that later changes
has to be tuned again. It measures triggering directly: how often a fresh agent,
given a realistic request and the person's installed skills, loads this skill.
Say what it costs first: 20 queries, 3 runs each and up to 6 descriptions is up
to 360 short runs, each carrying the full system prompt, so offer fewer repeats
or rounds. Run on this chat's own provider and model, so the result matches what
the person will see and no query reaches a more public model.

**1. Write 20 trigger queries** and save them to
`<workspace>/trigger-evals.json` as `[{"query": "…", "should_trigger": true}]`:

- 8 to 10 that should load the skill: the same need phrased formally and
  casually, requests that never name the skill or the file type, uncommon uses,
  and cases where another skill competes and this one should win.
- 8 to 10 that should not: near misses that share words or concepts with the
  skill but need something else. An obviously unrelated request tests nothing.
- Make each one concrete and substantive, as a real person types: a file path,
  column names, a little backstory, the odd typo or abbreviation, mixed lengths.
  A one-step request ("read this PDF") is answered directly and loads no skill
  whatever the description says, so it measures nothing. Weak: `"Format this
  data"`. Strong: `"my PI sent qc_metrics_march.xlsx and wants a column with the
  percent of reads passing filter, total is in C and passing in D i think"`.
  Put any file a query names in the trial's working folder, or the agent spends
  its actions looking for it.

**2. Have the person review the set** (a numbered list in the chat is enough)
before anything runs: bad queries produce a bad description. **3. Split it
once**, 60 percent for tuning and 40 percent held out, each with both kinds of
query, and keep that split for every round.

**4. Score a description.** Install the skill where discovery finds it, with
that description in its frontmatter, then run each query 3 times, each in a new
process:

```bash
biorouter run --no-session --output-format json --max-turns 5 \
  --provider <this chat's provider> --model <this chat's model> \
  -t "<query>" > trial.json
jq -e --arg s "<skill-name>" 'any(.messages[].content[]?
  | select(.type == "toolRequest") | .toolCall.value? // empty;
  ((.name | endswith("loadSkill")) and .arguments.name? == $s)
  or ((.name | endswith("execute_code"))
      and ((.arguments.code? // "") | contains("loadSkill") and contains($s))))' \
  trial.json   # exit status 0: the skill was loaded
```

The second test is there because Code Execution, on by default, can make the
`loadSkill` call inside an `execute_code` script. A new process per trial keeps
the score about the current text: the skill catalog notices a skill folder being
added or removed, but a description edited in place changes no folder it
watches, so a running app or chat can keep matching the old wording. A trial
that stops at the action cap (exit status 3) without a load counts as not
loaded; if transcripts show agents still exploring files when the cap hits,
raise `--max-turns` for every trial, not for one.

A query's trigger rate is the share of its 3 runs that loaded the skill. A
should-load query passes at 0.5 or more, a should-not query below 0.5. Score the
tuning and held-out sets separately, as passed queries over queries.

**5. Improve for up to 5 rounds.** Write a better description from the tuning
set's failures and the descriptions already tried: third person, what and when,
roughly 100 to 200 words and well under 1024 characters. Never look at held-out
results while writing it; that is what keeps the final score honest. Score each
new description on both sets, and stop early when the tuning set passes in full.

**6. Keep the round with the best held-out score** (on a tie, the shorter
description), put it in the skill's frontmatter, and show the person the old and
new descriptions with both scores.

Made by the Baranzini Lab (Wanjun Gu, UCSF), with ideas from skill-creator (Anthropic).
Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.
Copyright: Baranzini Lab, University of California, San Francisco.
Licensed under the Apache License, Version 2.0.
