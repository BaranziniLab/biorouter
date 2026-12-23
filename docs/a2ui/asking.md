# Asking with questions, forms and controls

> **What this is.** How the agent asks you something with answers to pick, a form or chart controls, how you answer on each surface, and what the agent is told.
> **Status:** Current.
> **Audience:** Biorouter users, and people who write prompts or extensions that ask.

The agent can ask in its answer instead of in prose. It writes a `Question`, a `Form` or
`Controls` in an A2UI block (see [interactive answers](../extensions/built-in/auto-visualiser.md)),
and Biorouter draws answers to press, fields to fill and sliders that move a chart. Your answer
goes back as a message in plain words, or into the agent's turn while it waits for you. The
components and their limits are in the embedded catalog,
[`catalog.json`](../../crates/biorouter-mcp/src/a2ui/catalog.json), and the desktop parts are in
[`ui/desktop/src/a2ui/ask/`](../../ui/desktop/src/a2ui/ask/ask.ts).

## The three ways to ask

| Component | What you see | Limits |
| --- | --- | --- |
| `Question` | One question with answers to pick, plus **Something else** for your own words and **Send** | 2 to 12 answers, a question of up to 300 characters, and up to three questions in one block, sent together |
| `Form` | Several fields at once, each holding the value the agent suggests, and **Send** | 1 to 12 fields and a title of up to 80 characters |
| `Controls` | Sliders, choices or switches under a chart in the same block | 1 to 4 fields, each a number, a choice of one, or yes or no |

- A question may let you pick several answers (`many`). A closed question (`closed`) has no
  **Something else** (`Options.tsx`). An answer may carry a note, a color or a small drawing of a
  chart type.
- A form field is a choice of 2 to 24 answers, a number (with a range, a step and a unit, or two
  numbers for a span), text, yes or no, a date or two dates, a table, or a file or folder. A table
  has up to 8 columns and 200 rows, and you either pick rows from it or edit its cells, never both
  (`validate.rs`).
- A field can wait for the answer of a field before it (`when`), or sit behind **More options**
  (`more`). A field behind **More options** cannot be required.
- In the desktop app a file field opens the system's file chooser. In a `biorouter serve` page you
  type the path (`FileField.tsx`).
- No question asks for a secret. A question, label or note that asks for a password, a passcode, an
  API key, a PIN, the number of a payment card or a bank account, or the credentials of a program,
  text shaped like a provider key, and a suggested path to a credentials file such as `~/.ssh` or
  `.env` are refused with "A2UI cannot request credentials". The refusal quotes the question it means,
  so the agent can ask the rest. Two rules read the words, and what either refuses is not drawn:
  - The words the [Biorouter Browser](../extensions/built-in/browser.md#protected-fields) goes by
    (`protected_fields/words.json`), read more strictly, because a question in a chat has nothing but
    its own words to go by. A PIN is refused whoever it belongs to, "Study PIN" too. The part named
    `form` there holds words that count only in a question ("card number", "bank account number") and
    the study words that look like them ("Library card number", "Hospital account number").
  - The list in `neverAsked` in `catalog.json`, which is older. A question that names something on it is
    refused however it is put: asked politely or at length ("Is it possible to share your password
    here?"), or as a survey question about habits ("How often do you change your password?"). Only
    the plain name of a thing that the first rule takes for ordinary is drawn, and two more things
    must hold:
    - It is a plain name: at most eight words, no question, with its mark or without ("What is the
      password policy", "When password was reset"), and no word that speaks to you or tells you to do
      something, such as "your", "please", "here", "enter" or "type", also in a note after it ("Password
      policy (enter below)"). "Type" may only end the name.
    - The words right beside the listed one make it another thing: "Pin site infection", "Password
      policy", "PIN type (mm)", "Study card number", "Nurse credentials (RN)". A word elsewhere in the
      name does not, so "Patient credit card number", "Card number for the clinic copay", "Debit PIN
      entry", "Number of the PIN" and "Staff credentials for REDCap" are refused.

    Social security and bank routing numbers are never drawn.

  Both are in [`secret_words.rs`](../../crates/biorouter-mcp/src/a2ui/secret_words.rs) and
  `secretWords.ts`; the key shapes and the paths are `no_key` and `file` in
  [`validate.rs`](../../crates/biorouter-mcp/src/a2ui/validate.rs).
- An A2UI question can be answered when it is in the agent's own prose or in a result of
  `a2ui__present_surface`. One inside any other tool's result, such as a figure's, is shown as
  words only (`toolResource.ts`).

## Answering in the desktop app

- Press **Send** under the question. Unless the agent is waiting for it (below), your answer
  becomes your next message, and it goes through the same checks as a message you type
  (`useAnswerDraft` in `composerDraft.ts`). If the message box already holds a draft, a file or
  queued messages, the answer is added to your draft for you to send.
- While the reply is still being written you can fill in the fields, but **Send** is off and the
  question says "Ready when the reply ends" (`AskBlock.tsx`).
- Cmd+Enter (Ctrl+Enter on Windows and Linux) sends from any field. Enter in a one line box moves
  to the next box, and sends when the question has only one field.
- **Edit in the composer** puts the words of your answer in the message box instead of sending
  them.
- Words shaped like an API key are held with a warning and **Send anyway** before they are sent,
  as in the message box (`apiKeyShapeIn` in `AskBlock.tsx`, `holdForKeyShape` in
  `ChatInput.tsx`).
- Moving a control redraws its chart and sends nothing. **Use these values** appears once
  something moved. It sends one message, "Use these values in" and the chart's title, then one
  line for each control (`ControlsRow.tsx`, `controlsWords` in `answerWords.ts`). Only a live chat
  offers it; in History and in a shared chat the controls still move the chart.

### Answers above the message box

A short question's answers are buttons, and pressing one is the whole answer (`isChips` in
`ask.ts`). A question is short when it picks one of 2 to 5 answers, each of at most 28 characters
and 90 in all, with no notes, colors or drawings, and it comes from the agent, not another
extension. Its words and its answers also must not name something hard to undo, such as delete,
replace, send, post, submit or pay (`HARD_TO_UNDO`).

The buttons stand above the message box when the box is empty and wide enough and no other
question is open. Otherwise they stay under the question (`askHost.ts`, `ChatInput.tsx`). They hide while you type. With the buttons
above the box:

- Up from the empty message box goes to them.
- Left and Right move between them. Enter or Space chooses, and so does a digit from 1 to 5 while
  an answer has the focus.
- Escape or Down goes back to the message box.
- A press in the first 300 ms after they appear does nothing (`CHIPS_GUARD_MS` in
  `AnswerChips.tsx`).

The same row offers **Continue** after a reply you stopped, or one that ended after a tool with no
words. It sends "Continue" (`offersContinue` in `askPane.ts`).

### Which question you can answer

A question closes once you send anything after it or the turn is stopped. History, a shared chat
and a subagent's tab never take an answer (`askState` in `openState.ts`). So in a live chat it is
the newest question you can answer, also after a reload. A closed question keeps its words and
one line naming what there was to choose, and your answer is your own message below it
(`ClosedAsk` in `AskBlock.tsx`).

## When the agent waits for your answer

The agent can hold its turn until you answer, by calling `a2ui__present_surface` with `wait: true`
and a `Question` or `Form` (`present_surface` in
[`tools.rs`](../../crates/biorouter-mcp/src/a2ui/tools.rs)). The tool's description tells it to do
so only when stopping would lose work in hand.

- "Waiting for your answer" stands at the end of the chat, where the working line usually is
  (`trailingActivity.ts`), and the message box reads "Or type your answer".
- Pick and press **Send**, or press **Skip** to let the agent go on without you. **Stop** still
  stops the turn.
- Words you type in the message box join the running turn, and then the question ends as skipped,
  so the agent reads your words next. If the turn does not take them, they come back to the box
  and the question keeps waiting. A message with an attachment, or one that starts with a slash
  command, goes the usual way and the question stays (`answerWithTypedWords` in `ChatInput.tsx`).
- If the wait ended just before your press, your answer goes into the message box with "The agent
  went on. Send this as a message." (`askPane.ts`).
- An A2UI question waits up to 4 minutes (`ANSWER_WITHIN` in `tools.rs`), and another extension's
  question up to 5 (`AskingServer::waits` in
  [`mcp_client.rs`](../../crates/biorouter/src/agents/mcp_client.rs)). When an A2UI question's time
  runs out, the question stays open in the chat, and you answer it as a message once the reply
  ends.

What the agent reads after an A2UI question that waits (`tools.rs`):

| What you did | What the agent reads |
| --- | --- |
| Sent an answer | "The person answered:" and the words of your answer |
| Pressed **Skip**, or wrote something instead | "The person did not pick an answer here. If a message from them follows, that is the answer. If not, use the most reasonable answer and say which." |
| Did not answer in 4 minutes | "No answer yet. The question stays open. Finish what you can with the most reasonable answer, say which, then stop." |

An extension can have a timeout for its calls. The time a question spends with you does not count
toward it, because the question has its own limit (`out_of_time` in `mcp_client.rs`, tested by
`a_timeout_of_the_extension_does_not_end_a_question` in
[`waiting_question.rs`](../../crates/biorouter/tests/waiting_question.rs)).

## Skipped and canceled questions

- **Skip** means you passed on the question. The extension receives MCP's `decline`, and writing
  your own words instead counts the same way (`ElicitationOutcome::Skipped` in
  [`action_required_manager.rs`](../../crates/biorouter/src/action_required_manager.rs)). Once the
  agent goes on without words from you, the question shows "Skipped" (`wasSkipped` in
  `openState.ts`).
- Canceled means nobody was there to answer, or the call ended first. The extension receives MCP's
  `cancel` (`ElicitationOutcome::Nobody`). A client that cancels through the daemon's answer route,
  `POST /action-required/elicitation`, leaves "Cancelled input request" and the question's id in
  the chat, a line only you see
  ([`routes/action_required.rs`](../../crates/biorouter-server/src/routes/action_required.rs)).

## Who can answer while the agent waits

A question holds the turn only where a person can answer it and the daemon can tell that a
person did (`elicitation_possible` in
[`user_surface.rs`](../../crates/biorouter/src/user_surface.rs), `can_wait_for_an_answer` in
`extension_manager.rs`). Everywhere else the call returns at once and the question is shown in the
answer instead.

| Where | What happens to a question that waits |
| --- | --- |
| The desktop app | You answer it in the chat. This holds when the chat runs on Claude Code or Codex too (`a_question_asked_over_the_bridge_is_answered_in_the_chat` in `tool_bridge_routes.rs`). |
| `biorouter session` at a terminal | It is asked at the terminal, as below. |
| A `biorouter serve` page | Nothing holds the turn. The question is in the answer, and you answer it as a message once the reply ends (`elicitation_no_user_key.rs`). Another extension's question is canceled at once (`someone_can_answer` in `mcp_client.rs`). |
| An ACP client | Nothing holds the turn, and your next message answers the question. Another extension's question is canceled with a note in the chat. |
| A subagent, a scheduled run, `biorouter run` without `-s`, or `POST /agent/call_tool` | An A2UI question does not hold the turn. The agent reads "No answer yet" and goes on (`where_nobody_can_answer_the_view_comes_back_at_once` in `waiting_question.rs`). |
| A script in Code Execution | Refused before the extension is reached. The agent is told a script cannot wait for an answer and to call `a2ui__present_surface` directly. |

## Questions from other extensions

Any MCP extension can ask a question (MCP elicitation). Biorouter draws it with the same parts,
under a line that names the extension: `Asked by the <name> extension`. The name is the one
the extension has in your Biorouter configuration, never the name its server gives itself
(`AskingServer` in `mcp_client.rs`, `ElicitationRequest.tsx`).

- Its fields come from the extension's schema: a list of values is a choice, and yes or no,
  numbers with bounds, text and dates draw as their own fields (`fromJsonSchema.ts`).
- In the app, a field that asks for a password, a code, a card value, a key or an account or social
  security number is left out, by the same two rules, and a note says so:
  "Not asked here: Password. An answer is kept in this chat, so Biorouter takes no passwords, codes
  or keys in one. Enter it in the extension's own settings." When that field is required, or is the
  only one, the question can only be skipped. When it is optional, you can answer the rest.
- It can be answered only while it waits, and its answers never stand above the message box.
- Its **Skip** is MCP's `decline` too.

## In the terminal

In `biorouter session`, a question that waits is asked on the terminal's error stream, one part at
a time ([`elicitation.rs`](../../crates/biorouter-cli/src/session/elicitation.rs)). Each choice is
numbered:

```text
S07 and S11 have each other's sex markers. What should I do?
1. Swap their labels (Both then match the sample sheet)
2. Leave both out (The model keeps 14 samples)
3. Keep them as they are
Or write your own answer.
```

- Answer with a number, several numbers such as `1,3`, an answer's label, or your own words. The
  line under the question names the keys: "Enter keeps the value shown, s skips", "Enter leaves it
  out, s skips", or "s skips".
- Enter on an empty line keeps the value shown, or leaves out a field that is not required. When
  there is neither, it asks again: "Type an answer, or s to skip."
- `s` skips, unless one of the answers is named S.
- Ctrl+C, or the end of the input, stops the question and the turn with it.
- An answer that arrives after its question ended goes as a message: "The question had ended, so
  your answer goes as a message." For another extension's form the answer is dropped: "The
  question had ended, so the answer was not sent."

In the terminal interface the question is shown in the transcript and answered in the message box.
Enter answers, `s` or Esc skips, and Ctrl+C stops the turn (`tui/mod.rs`, `tui/question.rs`).

When a chat's answer ends with one question that picks, a reply of `2`, `1,3` or an answer's label
is sent as the words of that answer. Anything else goes as you typed it (`short_reply` in
[`session/a2ui.rs`](../../crates/biorouter-cli/src/session/a2ui.rs)).

A run without a terminal, such as `biorouter run` without `-s`, cancels another extension's question
and says so on the error stream, naming the question and asking you to run interactively with `-s`
([`session/mod.rs`](../../crates/biorouter-cli/src/session/mod.rs)).

## Over ACP

An ACP connection cannot answer a question that waits, so nothing waits there
([`server.rs`](../../crates/biorouter-acp/src/server.rs)). A client without A2UI controls gets an
A2UI question as numbered text, and your next message answers it (`a2ui.rs` in
`crates/biorouter-acp`). Another extension's question is canceled, and the chat
says: "Biorouter cancelled the tool's question because this ACP connection can't collect form
answers. To answer it, try again in the Biorouter desktop app." More on ACP displays is in
[optional A2UI displays](../integrations/acp.md#optional-a2ui-displays).

## For prompt and extension authors

- `a2ui__describe_catalog` with `{"component": "Question"}`, `"Form"` or `"Controls"` gives the
  exact schema.
- A view sent with `wait: true` needs a `Question` or a `Form`, or the call fails with "wait needs
  a Question or a Form in the view."
- A question or form is plain text. Only `Controls` use a `$/` path, and each control's value must
  be a path the chart in the same block reads (`validate.rs`).
- An extension that is not A2UI asks through MCP elicitation, with flat fields in JSON Schema, and
  receives typed values back.

## Related documentation

- [Interactive answers with A2UI](../extensions/built-in/auto-visualiser.md): writing views, the component catalog and the figure kinds.
- [Plot figures](../extensions/built-in/plot-figures.md): the reference for kind `plot`.
- [ACP integration](../integrations/acp.md): how ACP clients receive A2UI views.
- [Command reference](../cli/command-reference.md): `biorouter session` and `biorouter run`.
- [A2UI index](README.md): the other pages in this folder.
