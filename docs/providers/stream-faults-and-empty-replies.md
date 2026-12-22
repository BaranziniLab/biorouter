# Stream faults, empty replies and streamed reasoning

> **What this is.** How the OpenAI-compatible stream decoder classifies an error that arrives inside
> a stream, what the agent does with an empty reply or one cut off during a tool call, how long a
> slow Bedrock reply may take, and how OpenRouter's streamed `reasoning_details` are stored and
> replayed.
> **Status:** Current. Covers issues #542 and #548, the December 16 notices for incomplete
> replies, request recovery in the shared agent loop, and the December 21 changes to Bedrock's time
> limits and cut tool calls.
> **Audience:** Maintainers of the OpenAI-compatible and Bedrock providers and the agent loop.

A review of BioRouterBench 1.1.0 found two upstream faults that ended a Biorouter turn where Codex
and Claude Code carried on: an error frame inside an OpenRouter stream ended the turn with
"Retrying will not help", and an empty reply ended the run as a normal finish with exit code 0 and
the answer missing. The same review found that a streamed reply stored one `reasoning_details`
entry per streamed delta, so replay resent tens of thousands of entries. The decoder lives in
`crates/biorouter/src/providers/formats/openai.rs` and serves OpenRouter, OpenAI, Azure, Databricks,
xAI, z.ai, the local servers and the custom OpenAI-format providers.

## An error inside a stream

A chunk carrying an `error` object is classified from `code`, `type` and OpenRouter's
`metadata.error_type`. The provider's message can echo the prompt. A safety verdict in that
message can prevent a retry. The message is never shown or used to authorize a retry.

| The frame says | Result |
| --- | --- |
| code 401 or 403, or `authentication`, `permission_denied` and similar | Authentication: not retried, credentials refreshed on the next turn |
| code 402, or `payment_required`, `insufficient_quota` | Quota: not retried |
| `content_filter`, `content_policy_violation`, `refusal` | The provider's content filter blocked the reply: not retried |
| llama-server's `exceed_context_size_error` | Context length, with the two numbers it carries |
| `context_length_exceeded` | Context length: compaction runs |
| `invalid_request_error` or status 400, 415 or 422 | The agent can repair the input and ask the same model to continue |
| Missing model or another hard 4xx status | The user needs to review the provider configuration |
| Unfamiliar generation failure | The agent can continue with a safe explanation, without transport retries |
| code 500 with type `server_error` | llama-server's server fault, unchanged (its "Compute error." and shared-cache sentences keep their meaning) |
| code 408, 429 or 5xx, or a transient `error_type` (`server`, `timeout`, `provider_overloaded`, `provider_unavailable`, `rate_limit_exceeded`) | A temporary failure, retried once by the agent, named by its code |

A choice with `finish_reason: "error"` beside an error object we do not otherwise recognise is a
temporary failure too, provided the code is a number or absent and no `error_type` is given:
OpenRouter's frames in the benchmark carried no string code and no type. An error finish with no error object at all used to decode as a
normal stop; it is now a temporary failure.

## How the agent recovers a request

The shared agent loop allows one recovery attempt by default. `BIOROUTER_PROVIDER_ERROR_RETRIES`
sets the limit for consecutive failures. Only a completed provider response resets the counter.
The normal turn, usage and cancellation limits still apply. Transport backoff and context-window
compaction have separate limits.

For a temporary failure before output, the next request carries a brief reason in its context.
After partial output or completed tools, the model sees a continuation note. It can use the
results, change its next step or ask for missing information. The harness never executes tools
while rebuilding the request.

An input rejection can make an identical retry fail before the model sees the new instructions.
`agents/provider_recovery.rs` changes the outgoing request for the rest of the turn. It can omit
rejected images, present previous tool calls as bounded text records, or withhold a rejected tool
list. The model receives a description of the change. Only model-visible tool output is eligible,
and file paths in a recovery record cannot load attachments. Saved images and tool records stay
intact. The Claude formatters also check historical attachments on every call, including after a
reload or compaction. An oversized screenshot can become a smaller preview or an omission notice.

On Anthropic and Bedrock streams, closing a tool's argument block only confirms its arguments.
The decoder waits for the provider to confirm a normal stop or tool use. If the stream
ends first or hits the output limit, pending calls fail with `incomplete_stream`. The decoder
keeps the text already received. A policy verdict discards the pending calls.

### A reply cut off during a tool call

A signed reply (Claude on Bedrock) that ends in the middle of a tool call cannot be stored: its
signature never covered the unfinished call. When nothing in that reply ran, Biorouter drops it,
puts every open view back to the stored history and sends the request again, once, under the same
budget as any other failed model call. The person sees "Trying again (1/1)…". The model is told
that the call did not run and to send long content in several smaller calls, because the same long
argument is likely to be cut again. If the second reply is cut too, the turn ends with
`signed_stream_truncated`, and Retry starts from the person's own message.

A reply that also held a finished call is never sent again, because that call may have run. A
reply whose tool arguments arrived whole but could not be read is not sent again either.

Live check, 2026-12-21, one request to Versa Bedrock: a long tool argument from Claude Opus 5.5
produced no bytes at all, headers included, for 127 seconds, and then a reply that ended inside the
tool call with no stop reason and no error.

Provider adapters should preserve typed errors and final usage. A safety verdict ends the turn
and asks the user to review the request. Credentials, exhausted quotas and local permission
failures also need operator action. Do not inject raw error bodies into model instructions.

## Slow replies on Bedrock

The time limit of a Bedrock request covers the wait for the response headers. Amazon Bedrock sends
those at once. A gateway in front of it may send them only when the reply is nearly complete, so for
a long reply that wait is the reply. A flat 300 seconds used to cut such a reply off and start it
again, up to seven times.

Amazon Bedrock and Versa Bedrock now share one rule (`BedrockTimeLimit` in
`crates/biorouter/src/providers/formats/bedrock.rs`, `with_retry_within` in
`crates/biorouter/src/providers/retry.rs`):

- One attempt may wait 60 seconds plus the time the largest reply it may write takes at 75 tokens a
  second, never less than 300 seconds. With the 64,000 token default that is about 15 minutes.
- An attempt that timed out is followed by at most two more. A gateway's own 408 or 504 counts as a
  timeout. Other passing failures keep the provider's retry settings.
- All attempts together take at most 20 minutes. The last one gets what is left, and none starts
  with less than a minute left.
- After that the turn ends with a message that gives the time waited and suggests a shorter reply.
  The agent does not send the request again.

`BEDROCK_OPERATION_TIMEOUT_SECS` replaces the first rule with a fixed number of seconds. A value
above 1200 also raises the 20 minutes to that value, and `0` removes the limit of an attempt; the 20
minutes then only decide whether another attempt starts. A saved chat records 300 for the sized
limit, which is what earlier releases recorded for their default.

Not known: whether Versa's gateway keeps a reply open past 300 seconds. In the same live check a
plain 64,000 token answer started after 6 seconds and finished in 167.

## An empty reply

A request that completes with no text, no thinking, no tool call and no record of work a coding
agent already did is an empty reply. A reply of whitespace counts. Nothing reached the person and
nothing ran, so the agent asks once more, with a note only the model sees ("Your previous reply was
empty…") and a passing notice for the person. The budget belongs to the whole reply and is never
reset, so a tool call between two empty replies does not buy a second attempt. A second empty
reply ends the turn with a stored notice and a `provider_failure` abort, which the CLI exits with as
a provider failure (exit code 70) rather than 0. A refusal, a filtered reply and a length cut are
not empty replies: a retry would only repeat them.

A reply the provider stopped before any text, for one of those reasons, is not asked again, and
the turn ends with one stored notice for the person that says why (live check, December 2026).
Before, it ended as a normal finish and the chat showed only the person's message: Claude Opus on
Versa Bedrock stopped with `content_filtered` after 0 output tokens. The notice names a content
filter (Bedrock's `content_filtered` or `guardrail_intervened`), a refusal (the Messages API's
`refusal`) or a chat that has filled the model's context window (`model_context_window_exceeded`),
and reads "The model returned an empty reply" for any other such stop. It is stored, so a reload
shows it, and no model is ever sent it. A length cut keeps its own path: it is continued, and the
turn ends with a notice only when the continuations run out. OpenAI-format providers report a
content filter as an error instead ([content-filter refusals](content-filter-refusals.md)).

Two other replies end with a stored notice of the same kind, and neither is asked again
(`reply_end_notice` in `crates/biorouter/src/agents/agent.rs`). A reply that holds a thought and
nothing else, on a natural stop, says "The model thought about your message but wrote no answer":
the desktop draws no thinking block, so the chat showed nothing. A reply whose words a content
filter or a refusal cut off keeps those words and says the reply is incomplete. Before, both ended
as a normal finish with nothing said.

A reply made of OpenRouter's structured reasoning and nothing else is not empty. The decoder turns
its readable text into one unsigned thinking block, which the OpenAI-format request builder drops
on replay; reasoning made only of encrypted entries adds nothing.

## Streamed reasoning details

OpenRouter streams one reasoning block as many deltas. The decoder now joins adjacent fragments of
one block as they arrive, at both places it reads them (before a tool call starts and while its
arguments stream), so a reply stores what a non-streamed reply would. The rule is narrow, because a
wrong merge breaks replay for that model:

- only `reasoning.text` (its `text`) and `reasoning.summary` (its `summary`) merge, and only into
  the entry just before with the same `type`, `id`, `index` and `format`; an absent field matches
  only an absent one;
- an entry with a `signature` is closed; a signature that arrives alone on a block's last fragment
  is kept on that block;
- `reasoning.encrypted` never merges, so its `data` is replayed byte for byte and in order;
- a field the rule does not know, or content that is not a string, keeps the delta as its own
  entry.

Replay is unchanged: a tool request stamped with OpenRouter's provenance carries the array, and the
next request inserts it into the matching assistant message once.

## Verifying

```bash
cargo test -p biorouter --test openrouter_stream_faults --test openrouter_reasoning_fragments --test output_recovery_agent_loop
cargo test -p biorouter --test signed_stream_truncation_agent_loop
cargo test -p biorouter --lib -- providers::formats::openai providers::openrouter
cargo test -p biorouter --lib -- providers::versa_bedrock providers::formats::bedrock providers::retry
```

## Related documentation

- [Content-filter refusals](content-filter-refusals.md): the policy refusal an in-stream `content_filter` code becomes.
- [Environment variables](../configuration/environment-variables.md): the Bedrock retry and time limit settings.
- [Common problems and fixes](../troubleshooting/common-problems-and-fixes.md): what a person sees when a provider fails mid-reply.
- [Model provider integration references](README.md): the index of this folder.
