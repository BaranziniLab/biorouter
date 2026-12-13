# Llama Server model catalog

> **What this is.** The two chat models the bundled Llama Server offers, where each comes from,
> how the sidecar starts one, how files are checked against their pins, the context, request and
> thinking policy it applies, and the two local decision models a second instance runs.
> **Status:** Current. Checked against `MODEL_CATALOG` and `RETIRED_MODELS` in
> [`crates/biorouter/src/providers/llamacpp.rs`](../../../crates/biorouter/src/providers/llamacpp.rs)
> and against [`llamacpp_sidecar.rs`](../../../crates/biorouter/src/providers/llamacpp_sidecar.rs)
> on 2026-10-10 at llama.cpp build b11429, and again on 2026-12-05 when the pin moved to build
> b12977; both models were run on b12977 on 2026-12-06, and Qwen3.8's pinned file was refreshed
> that day. The code is the source of truth.
> **Audience:** end users choosing a local model, and developers changing the catalog.

Until October 2026 the catalog offered seven Gemma 4 and Qwen3.6 models, defaulting to small
ones (Gemma 4 E4B, or Gemma 4 12B on large machines). An investigation into local models that
"kept returning JSON instead of doing the task" reproduced Ollama silently cutting the prompt
to about 2,000 tokens. Historical probes with Biorouter's whole ~31,000-40,000-token prompt
recorded 18 of 18 structured calls through Ollama for Qwen3.8 27B and Gemma 4 31B, and 9 of 9
through llama.cpp for Qwen3.8. Those probes check tool-call transport, not semantic grounding
or task-scope compliance. The catalog was cut to those two; the
[validation report](../../history/local-inference-2026-10/local-inference-validation.md) records the broader task results.

## The two models

| Name | Model | Source | Download | Memory |
| --- | --- | --- | --- | --- |
| `qwen3.8-27b` | Qwen3.8 27B, the default on every machine | `ggml-org/Qwen3.8-27B-GGUF:Q4_K_M`, the llama.cpp project's own conversion of the official weights (Qwen publishes no GGUF), with the official chat template | 19 GB | 32 GiB minimum, 48 GiB recommended |
| `gemma4-31b` | Gemma 4 31B | `google/gemma-4-31B-it-qat-q4_0-gguf:Q4_0`, Google's own quantization-aware-trained build | 18 GB | 32 GiB minimum, 48 GiB recommended |

Both are dense models with a 262,144-token native window, and both are Apache 2.0. Each catalog
entry pins the exact GGUF file name, byte size and SHA-256 of the upload it was tested with,
because llama.cpp's downloader cannot pin a repository revision and ggml-org has re-uploaded
files under the same names. Gemma 4's values were read from the Hugging Face API on 2026-10-09
and Qwen3.8's on 2026-12-06. How a file on disk is checked against its SHA-256 is under
[Checking files against their pins](#checking-files-against-their-pins).

### Qwen3.8's uploads

ggml-org has replaced `Qwen3.8-27B-Q4_K_M.gguf` three times. Every upload has its own size, so
the size check tells them apart:

| Uploaded | Revision | Bytes | SHA-256 | Notes |
| --- | --- | --- | --- | --- |
| 2026-08-14 | `97c30c65` | 18,973,870,432 | `31629f53165ab6a7dad8c9847dcfd1fdf55829dac1e6e748f4a68581b0033d34` | Never run by Biorouter's tests. |
| 2026-09-19 | `cc54a8a3` | 18,973,870,528 | `c600de0300ae8a0eb3a6c0b8b5561b8b96f16bd2c863c2a66c42de29d391a747` | The pin from 2026-10-09 to 2026-12-06. Runs on builds b11429 and b12977. |
| 2026-11-08 | `8ccda149` | 19,403,684,480 | `d15d4b6de55f662ac40e867702d31afe738d032fa06b829b2b1a21a49d4a48ee` | The 2026-09-19 tensor layout with the 2026-12-01 chat template. Not run. |
| 2026-12-01 | `04022f64` | 19,403,678,976 | `53c76c79094c8f908c185c12a7b341454be014f18bf43f140c4589890657c8cb` | The pin since 2026-12-06, and what a download fetches. Runs on b12977; b11429 cannot load it. |

All four hold the same model. The 18 weight files of `Qwen/Qwen3.8-27B` are identical at both
source revisions ggml-org converted (`1d4bf0f2` and `37561816`), and every upload carries the
same tokenizer. The 2026-11-08 conversion took the newer source revision, whose chat template
only adds `{% generation %}` markers; llama.cpp ignores them at both builds, so the prompt it
renders is unchanged. That conversion also keeps the output projections at Q8_0 instead of
Q6_K, which accounts for its extra 430 MB. The 2026-12-01 conversion joins `attn_qkv` with
`attn_gate` and `ssm_beta` with `ssm_alpha` in the 48 linear-attention layers. Build b11429
cannot load that (`tensor 'blk.0.ssm_beta.weight' not found`), so on b11429 a fresh download of
the default model never starts. Build b12977 accepts either layout, and the live runs on
2026-12-06 used the 2026-12-01 upload.

A copy of an older upload in the Hugging Face cache is still found, started with `-m`, and
logged at each launch as not the pinned upload. A model pulled into Ollama is Ollama's own
conversion and is never compared with the pin. A later check that verifies the SHA-256 has to
decide what such an older copy gets, because refusing it costs the person a 19 GB download.

Gemma 4's file has not changed since 2026-07-17 and still matches its pin (checked 2026-12-06).

Any other GGUF can still be run by giving a raw Hugging Face spec, `owner/repo:QUANT`, as the
model name. Such a spec is validated strictly before it reaches the server.

## Memory and suitability

`/llamacpp/status` rates each model for this machine, by GPU-addressable memory: unified memory
on Apple Silicon, detected VRAM on a discrete GPU, and system RAM where the bundled build has no
GPU.

| Status | When |
| --- | --- |
| `suitable` | At least the 48 GiB recommendation. |
| `above_recommendation` | Between the 32 GiB minimum and the recommendation: it runs, with less room for other apps. |
| `below_minimum` | Under 32 GiB. The model is still offered, with a warning, because there is no smaller model to offer instead. |
| `cpu_only` | An Intel Mac (the macOS x64 build has no Metal) or the bundled Linux build (CPU only). Expect a few tokens per second and many minutes before each chat's first reply. The message points to what is faster there: a cloud or institutional provider on an Intel Mac, whose Ollama build is CPU-only too, and an Ollama build with GPU support or a cloud provider on Linux. |
| `unknown_resources` | GPU memory could not be detected. |

## Names from earlier catalogs

Configurations, saved chats, workflows and app manifests may still name a retired model:
`gemma4`, `gemma4-e2b`, `gemma4-12b`, `gemma4-26b`, `qwen3.6`, `qwen3.6-27b`, or the first
catalog's `qwen3.5-*` and `gemma-4-*` names. Such a name means two different things:

- **To chat**, it runs the default model, `qwen3.8-27b`, and the log says so once. The
  `/llamacpp/ensure` and `/llamacpp/warmup` routes and `biorouter models local pull` resolve it
  the same way, so pulling a retired name downloads the default model and says so.
- **To delete**, it keeps its own former files. `/llamacpp/delete` and
  `biorouter models local rm gemma4` free the old Gemma 4 E4B download; they never touch
  Qwen3.8's.

On a server you run yourself (`LLAMACPP_EXTERNAL_HOST`) a model name is passed through
unchanged, because that server may route on it.

## How the sidecar starts a model

The sidecar looks for a copy already on disk before downloading anything:

1. **The catalog's Hugging Face file**, if it is in the cache. It is started with `-m`, so the
   start needs no network.
2. **A GGUF pulled into Ollama**: the model layer of `qwen3.8:27b-q4_K_M` or
   `gemma4:31b-it-q4_K_M`, or of the bare tag on a machine that is not Apple Silicon. On Apple
   Silicon the bare tag pulls an MLX build, which llama-server cannot load, so it does not count
   as downloaded.
3. **A download** with llama.cpp's `-hf`, into the shared model store (`OLLAMA_MODELS`, or
   `~/.ollama/models`). A catalog model also names its pinned file with `--hf-file`, so the
   download is the file of that name in the repository today. From build b12977 llama.cpp
   matches the quant in a spec only as a whole word, and `:Q4_0` alone no longer finds Gemma 4's
   `gemma-4-31B_q4_0-it.gguf`. A raw `owner/repo:QUANT` spec still relies on that match, so in
   its file name the quant must follow a `-`, `.` or `/` (as in `model-Q4_K_M.gguf`), not a `_`.

`biorouter models local list` labels each model with the copy the sidecar would start from, in
this order.

## Checking files against their pins

Every file a launch uses is hashed once and recorded in `<data>/llamacpp/verified.json`, with
its size, modification time, SHA-256 and where it came from: `downloaded` (fetched by Biorouter)
or `found` (already on the computer before the record existed). A later launch trusts the record
while the size and modification time are unchanged, so a 19 GB file is not hashed on every
start (`crates/biorouter/src/providers/llamacpp_verify.rs`).

- **A downloaded file that does not match its pin is refused**, with a sentence naming the file
  and **Download again**. It is never used: a chat model downloaded with `-hf` is hashed as soon
  as the server that fetched it answers, before any request reaches it, and that server is
  stopped on a mismatch. Until the check ends, `/llamacpp/status` reports `starting`.
- **A chat model file found on the computer** keeps working while it is hashed once in the
  background. If it does not match, its row on the Models page says "This file does not match
  the published one" and offers **Download again**; the model keeps working, so a person's chats
  never stop without notice.
- **An Ollama layer** is checked against the digest in its own file name
  (`sha256-<digest>`), which Ollama computed from its content, never against the Hugging Face
  pin: Ollama publishes its own conversion.

## Decision models

A second Llama Server instance runs the two local **decision models**, which answer a monitor's
or a workflow gate's questions through the Decision Model API and write no text
(`DECISION_MODEL_CATALOG`; `crates/biorouter/src/providers/llamacpp_decision_server.rs`). They are
never chat models: the chat path refuses their names and repositories, and a raw spec that turns
out to be a decision model is stopped once it loads.

| Name | Model | Source | Download | Memory |
| --- | --- | --- | --- | --- |
| `clef-flash-9b` | Clef-Flash 9B | `ggml-org/Clef-Flash-GGUF`, `Clef-Flash-Q4_K_M.gguf` and its image projector | 7.4 GB | 16 GiB minimum, 24 GiB recommended |
| `clef-27b` | Clef 27B | `ggml-org/Clef-GGUF`, `Clef-Q4_K_M.gguf` and its image projector | 20.2 GB | 32 GiB minimum, 64 GiB recommended beside a local chat model |

- **Pinned by commit.** Each file is downloaded at a pinned repository commit, with its size and
  SHA-256 read from the Hugging Face API, and refused on a mismatch like any downloaded file;
  its row in Models › Decision models then says so and offers **Download again**.
- **Its own instance.** Port 11544, its own key file (`<pid>.decision.key`) and pidfile
  (`<pid>.decision.pid`), reaped with the chat instance's. A chat model switch never stops it, and
  a decision request never waits on a chat generation. It runs for as long as the process that
  started it: the daemon keeps it after an install for the check that follows, while
  `biorouter models decision pull` stops it before the command ends. The key file is removed
  when the instance stops or fails its readiness check, and a server that never says which model
  it loaded fails that check.
- **One micro-batch.** The window is 16,384 tokens, and the batch and micro-batch are set to the
  same number, because a decision server needs the whole prompt in one micro-batch.
- **Images.** Both read images through `--mmproj`: at most 4 per request, each at most 4 MiB, sent
  as data URLs and counted as 1,024 tokens each in the window estimate. Those limits are starting
  values until the live image run measures them.
- **Always this computer.** The instance ignores `LLAMACPP_EXTERNAL_HOST` and
  `LLAMACPP_EXTRA_ARGS`, so its provider, `llamacpp_decision`, is always Private and local.
- **Suitability.** The same states as the chat catalog, counting the local chat model that runs
  beside it. A machine below the minimum is still offered the model, with that warning.

Install one from Models › Decision models › **Install…**, from the model picker, or with
`biorouter models decision pull clef-flash-9b`.

## Context window

The window is chosen by memory, not set to the model's full 262k, because a cache that size is
slow or impossible to allocate on a laptop:

| GPU-addressable memory | Window |
| --- | --- |
| 48 GiB or more | 131,072 tokens (128k) |
| Less than 48 GiB | 65,536 tokens (64k) |

There is no smaller automatic window. Biorouter's instructions and tool schemas alone take about
31,000 tokens with the default extensions and up to about 40,000 with more, so a 32k window
(the old small tier) failed the first request of every chat. If the server fails to start
because of memory at an automatic 128k, Biorouter retries startup at 64k. If startup still
fails at 64k, it stops with a message saying there is not enough memory. A memory or GPU
compute failure during generation discards the failed backend and reports guidance; the next
request starts a fresh server with the configured window. `LLAMACPP_CONTEXT_SIZE` pins a window
(`0` means automatic). The window the managed server actually allocated is read back from it,
so the context gauge matches it.

## Requests

- **One at a time.** The server runs with one request slot (`--parallel 1`;
  `LLAMACPP_PARALLEL` changes it). With llama-server's default of four slots sharing one cache,
  two requests of Biorouter's size could not both fit and both failed. A second request now
  waits inside Biorouter until the first finishes generating, and a model switch waits for
  requests in flight.
- **Progress during the prompt.** Streamed requests ask the server for `prompt_progress`
  updates, so a long first prompt keeps the connection alive.
- **Timeouts.** `LLAMACPP_TIMEOUT` limits silence, not the whole reply: 600 seconds by default,
  3,600 on a CPU-only machine. A timeout is never retried.
- **Output budget and sampling.** A request without a budget gets 16,384 tokens (32,768 with
  thinking on), and each model gets its vendor's recommended sampling unless the request sets
  its own.
- **Images.** The server starts without a vision projector, so an image in the conversation is
  replaced by a note saying the model cannot see it.

## Thinking

The server starts with thinking off (`LLAMACPP_ENABLE_THINKING=true` turns it on), and every
request from Biorouter states thinking explicitly, which overrides the server default either
way:

| Effort | Qwen3.8 27B | Gemma 4 31B |
| --- | --- | --- |
| Quick | off | off |
| Normal | as `LLAMACPP_ENABLE_THINKING` says; when on, `reasoning_effort: medium` | as `LLAMACPP_ENABLE_THINKING` says |
| Deep | on, `reasoning_effort: xhigh` | on |

Qwen3.8's template accepts only `low`, `medium` and `xhigh`: `high` makes the server answer HTTP
500, so it is never sent. Its template defaults to `xhigh`, which is why Normal names `medium`
instead of leaving the level out. The warm-up check and session titles always run with thinking
off. Reasoning is shown in the terminal, one block per thinking phase when the phase ends, if
`BIOROUTER_CLI_SHOW_THINKING` is set; the desktop app does not display it.

## Speed

Measured on 2026-10-10 on an Apple M4 Max with nothing else on the GPU, at llama.cpp build
b11429 (128k window, q8_0 KV cache, thinking off). On the current pin, b12977, the survey
harness re-measured the first two columns on 2026-12-06 with longer prompts (about 208 and 150
prompt tokens per second, 20.4 and 21.3 tokens per second of free text; see the
[QA checklist](model-catalog-qa-checklist.md#the-battery-per-model)); rewriting a file was not
re-measured:

| Model | Cold prompt of ~31,000 tokens | Free text | Rewriting a file |
| --- | --- | --- | --- |
| Qwen3.8 27B | 156 s (about 197 tokens/s) | 18.3 tokens/s | 37.0 tokens/s |
| Gemma 4 31B | 238 s for ~32,000 (about 136 tokens/s) | 16.9 tokens/s | 37.8 tokens/s |

These are cold-prefill timings without a reusable prompt cache. A shared cached prefix can
shorten the wait in later chats. Both models use
self-speculative decoding (`--spec-type ngram-simple`), which drafts from text already in the
conversation and needs no extra model: measured against no speculation, it was 2 to 4 times
faster at rewriting a file and 4 to 10% slower on free text. `LLAMACPP_SPEC_TYPE=none` turns it
off. A machine at the 32 GiB minimum has a fraction of these GPU cores and is several times
slower.

## Related documentation

- [Llama Server model catalog QA checklist](model-catalog-qa-checklist.md): how to verify a
  catalog or build change.
- [Llama Server provider](README.md): the folder index.
- [Ollama provider](../ollama/README.md): the other local provider, serving the same two models.
- [Choosing a model provider](../../getting-started/choosing-a-model-provider.md): where Llama
  Server sits among all the providers.
