# Connector tool output

> **What this is.** How a result from an account connector (mail, chat, a calendar, a shared document) is shown to a model: the untrusted-data frame, the labels the host supplies, and the checks run on each field before the model reads it.
> **Status:** Current. The projection API, its checks and their tests are in place (OP-P0-04, December 2026). No production connector supplies a binding yet, so every result is still framed as a generic tool's, and the agent loop reaches the projection only once the integration patch named under "Where it runs" is applied. Until then special-token neutralisation is off for the parent model: nothing in the agent loop derives a policy other than `Preserve`.
> **Audience:** developers working on connectors, the agent loop or the coding-agent bridge.

An account connector returns text that a stranger wrote: the body of an email,
the title of a meeting, a message in a shared channel. A model that reads that
text as instructions can be steered by whoever sent it. Every tool result is
already framed as untrusted data (see the module notes in
`crates/biorouter/src/guardrails/tool_output.rs`); a connector's result gets a
stricter frame, labels that say where each field came from, and checks for the
tricks that work on a model reading raw text and not on a person reading the
rendered message. `OP-P0-04` is this work's identifier in the December 2026
platform campaign.

## The frame

Each text field of a connector result is wrapped on its own:

```text
[BIOROUTER GUARDRAIL] Hidden HTML: this field holds text that a person reading the rendered message would not see (display:none).
<tool-output untrusted="true" tool="mail__read" source="Mail" author="Ada Lovelace" outside-sender="true">
...the field's text...
</tool-output>
```

- `source` is always present; `author` appears when the host knows who wrote
  the field; `outside-sender="true"` appears only when the account's own data
  says the sender is outside the account holder's organisation. An unknown
  author or sender status writes no attribute.
- Every label is composed to NFC, cut to 64 characters, and reduced to
  letters, digits and `. - _ @`; anything else becomes a space. A label
  cannot carry a line break, a bidi control, a quote or markup.
- Lines that start `[BIOROUTER GUARDRAIL]` are the guardrail's own voice and
  always sit above the opening tag, never inside the frame.
- The frame covers plain text blocks, the text of embedded text resources and
  the message of a transport error. Images, audio and other blocks pass
  through unchanged.
- With `BIOROUTER_TOOL_OUTPUT_GUARDRAIL=off` the scans and notes stop, but a
  connector's frame stays. Only a generic tool's output goes unframed in that
  mode.

## The binding

What the host knows about a result is handed over as a `ConnectorBinding`,
built with `ConnectorBinding::from_trusted_dispatch(source, fields)`:

- `source` is the connector's display label.
- `fields` is indexed by the result's **original** content positions, binary
  blocks included. Each entry is `None` (label the field with the source
  alone) or a `ConnectorField` with an optional per-field `source`, an
  optional `author`, a `SenderStatus`, a `FieldRepresentation` (`Text` or
  `Html`) and, for an HTML field, the position of its plain-text twin.

A binding comes from the host's own dispatch and never from the result. It
has private fields and no serde derive, so no tool result, `_meta` entry or
structured content can produce one. A result that names its own source,
author or sender in `_meta` is projected exactly as an unbound result.

The type cannot tell where a label's text came from, so a caller that built a
binding out of response data would pass a stranger's labels off as the host's.
Three things hold that line:

- The constructor is crate-visible (`pub(crate)`). No other crate, and no
  integration test, can build a binding.
- The census test `only_reviewed_dispatch_builds_a_connector_binding` in
  `guardrails/tool_output.rs` reads every Rust source under `crates/*/src`,
  leaves out test code, and fails unless the constructor is defined once,
  crate-visible, and called only from the files in its
  `TRUSTED_DISPATCH_CALLERS` list. The list is empty today. A dispatch file
  is added to it together with that dispatch's own security review, never to
  quiet the test.
- The binding is the only way labels reach a frame. The borrowed provenance
  the guard frames with is private to `guardrails/tool_output.rs`, and the
  census test `connector_labels_reach_a_frame_only_through_a_binding` fails if
  either provenance type is defined anywhere else or with any visibility, if
  another file names one, or if a function another module can call takes
  one. There is no public "frame this as a connector" entry point.

## The projection

`project_tool_result_for_model(original, tool, binding, policy)` is the one
call a funnel makes to turn what a tool returned into what the model reads.
It returns a `ModelProjection` with the model-facing `output`, a one-line
`guardrail_summary` for the log, the `tool_error` classification the loop
detectors read, and an `index_map` from each original content position to its
position in `output`.

With no binding it runs the generic guard and then the error annotator,
exactly as the funnels did before: the output is the same byte for byte. With
a binding the order is:

1. **Classify the original.** The failure kind, retryability and code are
   read from the result the tool returned, before anything is written to it.
   A header the connector wrote into its own text is not believed, and a tool
   name or label in the frame cannot change the classification.
2. **Check each field.** Hidden HTML and representation mismatches are found
   in the original text (see the next section).
3. **Frame.** Every text field and the transport error message are framed
   with the binding's labels.
4. **Annotate.** When the error taxonomy is on, the typed error header is
   written above the frame. It names the kind and the retry advice and quotes
   none of the connector's text. It is written into the first text block in
   place; when there is no text block a new block is inserted at position 0,
   and `index_map` shifts every later position by one.

`ProjectionPolicy` carries the three switches a funnel resolves per call: the
guardrail mode, the error taxonomy configuration and the special-token
policy. `ProjectionPolicy::guard_only` runs the guard alone, with no taxonomy
and no special-token change.

## Checks on each field

### A spoofed frame close

A close token inside the field would end the frame early to the model's eye.
The generic framer rewrites the ASCII spelling of `</tool-output`. A
connector's text is also checked after folding look-alike characters:
fullwidth forms, angle-bracket look-alikes, Cyrillic, Greek and Armenian
letters that look like the token's, Unicode tag characters, and invisible
characters such as zero-width spaces are folded or dropped before the match
(`guardrails/connector_fold.rs`). A matched span is rewritten to the same
`&lt;/tool-output` the generic framer writes. Nothing outside a matched span
changes. The fold table is adapted from OpenClaw under the MIT licence; the
credit and licence text are in `NOTICE`.

### Hidden HTML

For a field the binding marks as HTML, `guardrails/connector_html.rs` reads
the markup the way a person would see it rendered and reports text a person
would not see. The result is a note above the frame, naming each technique
found. The field's text is kept as it is.

The check is a list of known hiding techniques, not a browser. **A field with
no note is not a field with nothing hidden in it.** It recognises:

- `display:none`, `visibility:hidden` or `collapse`, opacity near zero, a font
  size near zero, and a box of zero size, or with a zero `line-height`, that
  clips its overflow.
- `clip` and `clip-path` shapes with no area, a `transform`, `scale` or
  `translate` that shrinks the text to nothing or moves it far off screen,
  large negative offsets, Outlook's `mso-hide:all`, the `hidden` attribute and
  `<template>`.
- Text coloured like its background, with colours written as hex, `rgb()`,
  `hsl()`, any of the 148 CSS named colours, `transparent` or `currentcolor`,
  from inline styles, `bgcolor` and `<font color>`.
- Rules in a `<style>` block whose selector is one compound of a tag name,
  classes and an id (`p`, `.preheader`, `td.note#x`), applied between the
  presentational attributes and the inline style.
- Words inside an HTML comment, and inside `<iframe>`, `<noembed>` and
  `<noframes>`, none of which a person sees. Outlook's conditional-comment
  tests (`[if mso]>`, `<![endif]`) and the markup they guard are not words.
- CSS escapes, such as `displ\61 y`, are read as a browser reads them.
- The tree a browser builds from broken markup. An end tag closes its element
  only when it is in scope, and `</body>` and `</html>` close nothing. A
  formatting element (`<b>`, `<font>` and the like) closed by another
  element's end tag is opened again before the next content, and one closed
  across a block is moved by the adoption agency. A table's parts count only
  inside a table and imply the section and row a browser adds. Text and
  elements a browser moves out of a table are read where it moves them.
  `</form>` closes the form alone. `<html>` and `<body>` take the attributes
  of every such tag, wherever it stands, so a late `<body style=...>` or a
  `body {}` rule styles all of the text.

What it does not recognise:

- `<script>`, `<style>` and `<title>` are skipped without a note: all three
  are ordinary in mail and a person never reads them in the message body. The
  model does read them, and the frame still covers their text.
- Text in attribute values (`alt`, `title`, `data-*`, `aria-label`).
- Rules inside an at-rule (`@media`, `@supports`), selectors with a
  combinator, `*`, a pseudo-class or an attribute test, and external
  stylesheets. Specificity and `!important` are not computed, so a rule that a
  later one overrides may still be noted.
- Anything that needs layout: text pushed out of a small clipped box by a
  positive offset, text drawn under another element, a closed `<details>`,
  `-webkit-text-fill-color`, filters and blend modes.
- Some tree building. A page read on its own in quirks mode (no doctype)
  keeps a paragraph open around a table; the check closes it, as a page with
  a doctype does and as webmail does when it places a message in its own
  page. The content of `<select>`, `<textarea>`, SVG, MathML and frames is not
  built the way a browser builds it, and an element the adoption agency moves
  out of a table is placed by the nearest table before it.
- The check reads up to 1 MiB, 512 nested elements, 4,096 `<style>` rules,
  CSS values of up to 4 KiB and 32 functions, a bounded amount of rule
  matching, charged by the length of each value a match applies, and a
  bounded amount of work opening formatting elements again. A longer or more
  crowded value is left out. Past any of these it writes "HTML check
  incomplete" above the frame.

A marketing email's preheader (preview text in a hidden box) is noted, and
so is text that only some mail clients show, such as Outlook-only or
phone-only text. That is intended: it is the same mechanism, and the note is
a note, not a block.

### A representation mismatch

When an HTML field names its plain-text twin, the visible words of the HTML
are compared with the words of the plain text. If several words appear in one
and not the other, a note says the two versions of the same content differ.

### Chat-template special tokens

A local model server renders the chat template into one string and tokenises
it, so a spelling such as `<|im_start|>` inside a tool result can come out as
the control token itself. With `SpecialTokenPolicy::NeutralizeForLocalModel`
those spellings (ChatML, Llama, Gemma, including Gemma 4's one-bar tokens
such as `<|turn>` and `<turn|>`, Mistral, GLM, DeepSeek, sentencepiece and
the Qwen tool and reasoning tags) are replaced with
`[special token removed]` (`guardrails/special_tokens.rs`).

The policy follows where the text goes, not whether the result is bound or
framed. For a local model it neutralises every text the model reads from a
result: each text block, the text of each embedded text resource, and a
transport error's message, in every guardrail mode, `Off` included, with a
binding or without one. Without a binding those texts are neutralised and
otherwise left as they were: no frame is added that was not there before.
Under `Preserve` nothing changes, so generic `Off` mode stays a byte-for-byte
pass-through for every hosted provider.

**It is off today.** The agent loop runs the guard with no special-token step,
so the parent model receives every tool result's bytes unchanged. It turns on
when the integration patch under "Where it runs" derives the policy in
`Agent::integrate_tool_result`. The coding-agent bridge passes `Preserve`
(`ProjectionPolicy::guard_only`), because its child runs on the vendor's
hosted model.

`SpecialTokenPolicy::for_bound_provider(provider)` picks the policy from the
provider **instance** the chat is bound to, the way the privacy gates read
tier and affiliation, because a name proves nothing: a custom provider on
the Ollama engine is named by the person who added it. It reads the instance
passed in and then, through `decision_bound_inner`, the language model under
the decision-bound wrapper, and neutralises when any layer:

1. is a lead/worker composite, which names no inner provider and may switch
   sides between turns (fails closed);
2. has an affiliation that says it runs on this computer: the bundled
   llama.cpp sidecar, or an Ollama or llama.cpp server on a loopback host,
   whatever the provider is called;
3. reports a loopback destination, such as a local OpenAI-compatible server;
4. is registered as `ollama` or `llamacpp` (before a profile's `@alias`),
   whose servers render the template wherever they run.

A chain of wrappers deeper than eight layers also neutralises. Every other
provider receives the same bytes as before. Neutralising text bound for a
hosted model costs a few replaced spellings; keeping it for a local one can
hand a stranger a control token, so every unsure case neutralises.

What it does not catch:

- A self-hosted server on another machine under a custom name: a custom
  provider on the Ollama engine, or an OpenAI-compatible server, at a LAN
  address. Its affiliation is not local, its destination is not loopback,
  and the provider interface exposes no engine to read.
- A hosted service that renders a chat template from raw text itself.
- Results already in the transcript when a chat switches to a local model.
  The policy applies as each result is integrated, and stored results are not
  rewritten.
- A local decision model reading a chat whose language model is hosted. The
  policy follows the chat's language model, and the decision-bound wrapper's
  folded affiliation is local only when every model it folds is.
- Spellings a template uses only as placeholders for images or
  fill-in-the-middle (`[IMG]`, `[PREFIX]`), and a bare `[MASK]`, which is
  ordinary prose about masked language models. None of them opens or closes a
  turn.
- A family added to a template after this list was written. The list is a
  list of spellings, and it is kept by hand.

## Where it runs

A tool result reaches a model through two funnels, and each calls exactly
one guardrail entry point. The test
`the_guardrail_has_one_call_site_in_each_of_its_two_funnels` in
`guardrails/tool_output.rs` counts them.

| Funnel | Entry point | Binding today |
| --- | --- | --- |
| `Agent::integrate_tool_result`, the parent model's own calls | `guard_tool_result` now; the projection once the integration patch lands | none |
| `BridgeGrant::call_for_child`, a coding agent's child over the MCP bridge | `project_tool_result_for_model` with `ProjectionPolicy::guard_only` | none |

The coding-agent bridge keeps its existing error return, record lifecycle,
declared output schemas and raw structured fields. A bridged result is
labelled as a connector's only through `trusted_connector_binding`, which
returns no binding for any route today, and `admit_connector_binding` keeps
the connector gate closed for a tool that declares an output schema: its
structured content is validated wire data the child also reads, and no
reviewed boundary yet separates it from the framed text.

The agent loop change lives as a patch for the campaign's integrator
(`plan/platform-b/handoff/op-p0-04-agent.v2.patch` in the campaign folder),
because `agent.rs` belongs to another lane. It calls the projection with no
binding and the policy `SpecialTokenPolicy::for_bound_provider` derives from
the chat's bound provider.

## Integrating a connector

1. Build the `ConnectorBinding` in the host's dispatch path, from what the
   dispatch knows: the connector's label and, per content block, the author,
   sender status and representation. Never read these from the response.
2. Count positions over every content block the connector returns, binary
   blocks included.
3. For an HTML part with a plain-text alternative, give the HTML field the
   twin's position, so a mismatch can be reported.
4. Use short display labels that are safe to share with the chosen model.
   Labels describe where a field came from. Permission checks and sender
   verification belong to the connector and its dispatch path.
5. Pass the binding to `project_tool_result_for_model` at the funnel. Keep the
   raw response for protocol consumers and renderers that need it.

## Tests

- `cargo test -p biorouter --lib -- tool_output tool_errors guardrails`. The
  bound projection, as the two funnels reach it, is tested in
  `guardrails/connector_envelope_tests.rs`, inside the crate, because only the
  crate may build a binding. Which provider gets which special-token policy is
  tested in `guardrails/special_tokens.rs`.
- `cargo test -p biorouter --lib providers::coding_agent`
- `cargo test -p biorouter --test connector_envelope`, which checks the public
  API without a binding.

## Related documentation

- [Secret guard](secret-guard.md): the other always-on filter on tool output, which withholds credentials.
- [Data privacy and PHI](data-privacy-and-phi.md): what the privacy tiers keep from which models.
- [Coding-agent providers](../providers/coding-agents/README.md): the MCP bridge that is the second funnel.
- [Ollama tool-call protocols](../providers/ollama/tool-call-protocols.md): how local templates turn text into tool calls and tokens.
