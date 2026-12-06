# Tool output a model reads

> **What this is.** How every tool result, a connector's included, is shown to a model: the untrusted-data frame, the match that keeps a body from closing it in any spelling, and the special-token policy for providers that read chat-template tokens out of text.
> **Status:** Current. The frame, the close-token fold and the special-token policy are in place with their tests (OP-P0-04, December 2026). Both funnels call the projection: the parent model's funnel with the special-token policy of the provider the chat is bound to, and the coding-agent bridge with the guard alone and `Preserve`; a provider that reads template tokens also respells stored tool results in each request it builds (see "Where it runs"). The connector binding this page used to describe was removed in the same December 2026 change (see "What was removed").
> **Audience:** developers working on tools, connectors, providers, the agent loop or the coding-agent bridge.

A tool can return text that a stranger wrote: the body of an email, a web page,
a message in a shared channel. A model that reads that text as instructions can
be steered by whoever wrote it. Every tool result is therefore framed as
untrusted data before it reaches a model (see the module notes in
`crates/biorouter/src/guardrails/tool_output.rs`), and the frame holds whatever
the body says. `OP-P0-04` is this work's identifier among the December 2026
platform changes.

## The frame

Each text block of a successful result is wrapped on its own:

```text
[BIOROUTER GUARDRAIL] Tool output flagged: ...
<tool-output untrusted="true" tool="files__read">
...the block's text...
</tool-output>
```

- The frame names the tool and nothing else. The name is cut to 64
  characters, and quotes, angle brackets, `&` and control characters are
  dropped from it. Nothing a result says about itself, in its text, its
  `_meta` or its structured content, adds a label.
- Lines that start `[BIOROUTER GUARDRAIL]` are the guardrail's own voice and
  always sit above the opening tag, never inside the frame.
- The text of an embedded text resource and the message of a transport error
  are not framed. Images, audio and other blocks pass through unchanged.
- With `BIOROUTER_TOOL_OUTPUT_GUARDRAIL=off` nothing is framed or scanned.
  Under the `Preserve` special-token policy the result is then byte for byte
  what the tool returned.

## A spoofed frame close

A close token inside a body would end the frame early to the model's eye, and
everything after it would read as outside the untrusted region. Every frame,
for every tool, rewrites the close token in any spelling a model would read as
one (`guardrails/connector_fold.rs`): fullwidth forms, angle-bracket
look-alikes, Cyrillic, Greek and Armenian letters that look like the token's,
Unicode tag characters and invisible characters such as zero-width spaces are
folded or dropped before the match, and `-`, `_` or whitespace between the two
words all count. A matched span is rewritten to `&lt;/tool-output`.

An ASCII close token, in any case, comes out exactly as it did before this
match covered every frame, so ordinary output is unchanged. Nothing outside a
matched span changes. The display paths (`guardrails/tool_output_display.rs`)
restore the ASCII spelling when they unwrap a frame for a person. Until
December 2026 only a connector's frame used the wider match and every other
frame matched the ASCII spelling alone; the wider match now runs for every
result.

The fold table is adapted from OpenClaw under the MIT licence; the credit and
licence text are in `NOTICE`.

## The projection

`project_tool_result_for_model(original, tool, policy)` is the one call a
funnel makes to turn what a tool returned into what the model reads. It runs
the guard and then the error annotator, byte for byte what the two steps do on
their own, and returns a `ModelProjection`: the model-facing `output`, a
one-line `guardrail_summary` for the log, the `tool_error` classification the
loop detectors read, and an `index_map` from each original content position to
its position in `output`. The annotator inserts a header block at position 0
when a failed result has no text block to carry it, and `index_map` then
shifts every later position by one.

`ProjectionPolicy` carries the three switches a funnel resolves per call: the
guardrail mode, the error taxonomy configuration and the special-token policy.
`ProjectionPolicy::guard_only` runs the guard alone, with no taxonomy and no
special-token change.

## Chat-template special tokens

A hosted API receives a tool result as a JSON string and tokenises it as text.
Some model servers instead render the chat template into one string and
tokenise that, so a spelling such as `<|im_start|>` inside a tool result can
come out as the control token itself, ending the tool turn and opening a
system turn that no frame can contain. With
`SpecialTokenPolicy::NeutralizeForLocalModel` those spellings are replaced
with `[special token removed]` (`guardrails/special_tokens.rs`). The families
are described there by shape: the two-bar `<|name|>` tokens and their
fullwidth-bar forms, the one-bar turn tokens such as `<|turn>` and `<turn|>`,
bracketed instruction, system, tool and reasoning tokens such as `[INST]`, the
`[gMASK]` and `<sop>` family, the `<bos>` family with `<s>`, `</s>`, `<mask>`
and `<unusedN>`, and the `<tool_call>`, `<tool_response>` and `<think>` tags
some templates treat as special.

The policy follows where the text goes, not whether it is framed. When it
neutralises, it does so in every text a model reads from a result: each text
block, the text of each embedded text resource and a transport error's
message, in every guardrail mode, `Off` included. Those texts are otherwise
left as they were, and no frame is added that was not there before. Under
`Preserve` nothing changes.

### Which policy a chat gets

The policy is a property of the provider, not something the guardrail works
out. `Provider::reads_chat_template_tokens_from_text()` defaults to `false`,
and a provider whose server renders the chat template from the text it is
sent answers `true`. `SpecialTokenPolicy::for_provider(provider)` reads that
one method: `true` neutralises, `false` preserves. The guardrail names no
provider.

- The two built-in local-model engines answer `true` wherever their server
  runs, on this computer or on another machine, and so does a custom provider
  whose engine is the one of them a custom provider can use. Search for the
  method name to see which providers declare it.
- Every wrapper that delegates to another provider forwards the answer. The
  decision-bound wrapper and the profiled wrapper forward their inner
  provider's answer, a lead/worker pair answers `true` when either half does,
  because either may serve the next turn, and the recording test provider
  forwards its inner provider's answer while it records.
- The decision service's own model keeps the default: it is offered no tools
  and is not sent tool results as chat text.

Every provider that does not declare the method receives the bytes it always
did.

What it does not catch:

- A custom provider on an engine that does not declare the method, pointed at
  a server that renders templates from text, on this computer or elsewhere.
  It gets `Preserve`. An earlier draft also neutralised for a loopback
  destination or a local affiliation; that read was removed with the names,
  and the provider interface does not say what server sits behind such an
  engine.
- A hosted service that renders a chat template from raw text itself.
- Text that is not a tool result. The person's own messages and the model's
  replies are sent as written, to every provider; only tool results are
  rewritten, as they are integrated and again as a request is built (see
  "Where it runs").
- A decision model reading a chat. The policy follows the chat's language
  model.
- Spellings a template uses only as placeholders for images or
  fill-in-the-middle (`[IMG]`, `[PREFIX]`), and a bare `[MASK]`, which is
  ordinary prose about masked language models. None of them opens or closes a
  turn.
- A family added to a template after the list was written. The list is a list
  of spellings, kept by hand.

### Why `<s>` and `</s>` stay in the list

`<s>` is also the HTML strikethrough tag, so the list was measured before
keeping it. On 2026-12-03 a scratch script outside the repository counted
matches of `</?s>`, of `<(bos|eos|pad|unk)>` and of `<mask>`:

| Corpus | Files | Size | `</?s>` | `<bos>` family | `<mask>` |
| --- | --- | --- | --- | --- | --- |
| Markdown tracked in the repository | 744 | 19.8 MB | 0 | 0 | 0 |
| HTML tracked in the repository | 149 | 3.1 MB | 0 | 0 | 0 |
| Test fixtures tracked in the repository | 180 | 0.9 MB | 4, in 2 files | 0 | 0 |
| Cached web pages a tool fetched on the development machine (86 of them HTML) | 173 | 6.9 MB | 0 | 0 | 0 |
| Generated HTML figures cached on the development machine | 3,745 | 1.6 GB | 0 | 0 | 0 |

The four hits are in two chat-template fixtures, where `</s>` is the
end-of-sequence token the template writes: the case the entry exists for.
Nothing else in about 1.65 GB of text held either spelling. Both entries stay.
Neutralising only ever applies to a provider that reads template tokens from
text, and the cost of a false match there is a strikethrough tag replaced by
`[special token removed]` with the struck words kept, against handing a
stranger an end-of-sequence token.

## Where it runs

A tool result reaches a model through two funnels, and each calls exactly one
guardrail entry point. The test
`the_guardrail_has_one_call_site_in_each_of_its_two_funnels` in
`guardrails/tool_output.rs` counts them.

| Funnel | Entry point | Special-token policy |
| --- | --- | --- |
| `Agent::integrate_tool_result`, the parent model's own calls | `project_tool_result_for_model` | `SpecialTokenPolicy::for_provider` of the provider the chat is bound to (`Agent::bound_special_token_policy`), and `Preserve` when no provider is bound |
| `BridgeGrant::call_for_child`, a coding agent's child over the MCP bridge | `project_tool_result_for_model` with `ProjectionPolicy::guard_only` | `Preserve`: the child runs on a hosted model |

The coding-agent bridge keeps its existing error return, record lifecycle,
declared output schemas and raw structured fields, and frames every bridged
result as it frames any other.

Results already in the transcript are respelled in each request as it is
built. A result integrated while the chat was bound to a provider that
declares nothing is stored with its spellings, so every provider that declares
the property passes the conversation through
`tool_output::neutralize_tool_responses` with its own policy as it builds a
request: both request formats of the one built-in engine, and the blocking and
streamed requests of the other. It rewrites each tool result as the projection
does (text blocks, embedded text resources, transport error messages) and
leaves every other message as it is. When no tool result holds a spelling it
lends the conversation back unchanged, and a provider that does not declare
the property never calls it, so every other request is built from the
messages it was given. Nothing stored is changed by this pass. The
projection's own rewrite is stored, so a result integrated while the chat was
bound to a provider that declares the property keeps
`[special token removed]` after the chat moves to a hosted model.

The test `every_provider_that_reads_template_tokens_respells_each_request_it_builds`
in `providers/template_tokens_tests.rs` finds every provider source file that
declares the property, naming none, and fails unless each function there that
builds a request through a message formatter from `providers/formats/` first
passes its messages through `neutralize_tool_responses` with the provider's
own policy.

## What was removed

Until December 2026 this page described a `ConnectorBinding`: per-field
source, author and outside-sender labels a host's dispatch could hand the
projection, a check for hidden HTML (`guardrails/connector_html.rs`) and a
comparison between an HTML part and its plain-text twin. No dispatch in the
workspace ever built a binding, so that half of the projection had no
producer, and it was removed with its tests. Labels that say where a field
came from, if a connector needs them, start again from a dispatch that can
supply them and its own security review. An author label among them must come
from the connector's vetted display label, never from message content such as
a sender name a message carries.

## Tests

- `cargo test -p biorouter --lib -- tool_output tool_errors guardrails special_tokens`
- `cargo test -p biorouter --lib -- template_tokens reads_template_tokens`, the
  provider capability: the built-in engines, a custom provider on a local
  engine, and every delegating wrapper.
- `cargo test -p biorouter --lib -- a_result_stored_under_a_hosted_model_is_respelled_in_the_request`:
  each built-in engine's requests, built from a conversation whose results
  were stored under a provider that declares nothing.
- `cargo test -p biorouter --lib providers::coding_agent`
- `cargo test -p biorouter --test connector_envelope`, which checks the
  public API from outside the crate.

## Related documentation

- [Secret guard](secret-guard.md): the other always-on filter on tool output, which withholds credentials.
- [Data privacy and PHI](data-privacy-and-phi.md): what the privacy tiers keep from which models.
- [Coding-agent providers](../providers/coding-agents/README.md): the MCP bridge that is the second funnel.
- [Local model tool-call protocols](../providers/ollama/tool-call-protocols.md): how local templates turn text into tool calls and tokens.
