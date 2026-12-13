# Llama Server model catalog QA checklist

> **What this is.** A repeatable checklist, plus the automated harnesses that execute most of
> it, for verifying every model in the bundled **Llama Server** (`llamacpp`) provider catalog:
> availability, correctness, tool calling at the size of a real first turn, streaming, speed,
> and the security invariants the managed sidecar must keep.
> **Status:** Current. Rewritten on 2026-10-10 for the two-model catalog at llama.cpp build
> b11429, updated on 2026-12-05 for the pin's move to build b12977, and run against b12977 on
> 2026-12-06 (the integration suite and the survey, both models). Checked against
> [`crates/biorouter/src/providers/llamacpp.rs`](../../../crates/biorouter/src/providers/llamacpp.rs)
> and [`crates/biorouter/src/providers/llamacpp_sidecar.rs`](../../../crates/biorouter/src/providers/llamacpp_sidecar.rs),
> which stay the source of truth. A pass is only meaningful against the build it ran on.
> **Audience:** developers working on the `llamacpp` provider and its managed sidecar.

The Llama Server provider gives zero-setup local inference: the desktop app bundles a pinned
`llama-server` binary from llama.cpp and manages it as a sidecar process. llama.cpp releases
several times a day without semantic versioning, so run this checklist whenever
`LLAMA_SERVER_BUILD` or `MODEL_CATALOG` changes. Everything here exercises Biorouter's own
provider and sidecar, not raw llama.cpp.

## What is under test

The catalog holds exactly two models. Read `MODEL_CATALOG` before running anything; the table
below is a snapshot of it.

| Name | Model | Source GGUF | Download | Memory |
| --- | --- | --- | --- | --- |
| `qwen3.8-27b` (default on every machine) | Qwen3.8 27B | `ggml-org/Qwen3.8-27B-GGUF:Q4_K_M` | 19 GB | 32 GiB minimum, 48 GiB recommended |
| `gemma4-31b` | Gemma 4 31B | `google/gemma-4-31B-it-qat-q4_0-gguf:Q4_0` | 18 GB | 32 GiB minimum, 48 GiB recommended |

Each entry also pins the GGUF file's name, byte size and SHA-256. A model already pulled into
Ollama as a GGUF (`qwen3.8:27b-q4_K_M`, `gemma4:31b-it-q4_K_M`, or the bare tag on a machine
that is not Apple Silicon) is reused without a download. Names from earlier catalogs
(`gemma4`, `gemma4-12b`, `qwen3.6` and others in `RETIRED_MODELS`) start the default model when
chatting and delete their own files when deleting.

## Automated harnesses

Two `#[ignore]`d test binaries run real servers and real models. Both need the pinned binary,
which the desktop packaging step (`ui/desktop/scripts/fetch-llama-server.js`) downloads into
`ui/desktop/src/bin/llamacpp/`, and both should run in an isolated root so they do not read or
write your own settings:

```bash
export BIOROUTER_LLAMACPP_BIN=ui/desktop/src/bin/llamacpp/llama-server
export BIOROUTER_PATH_ROOT="$(mktemp -d)"
```

### The integration suite (one model, hard assertions)

[`crates/biorouter/tests/llamacpp_integration.rs`](../../../crates/biorouter/tests/llamacpp_integration.rs)
runs the default model, or `LLAMACPP_TEST_MODEL` (a catalog name or a raw spec), through every
failure the 2026-10 investigation found:

```bash
cargo test -p biorouter --test llamacpp_integration -- --ignored --test-threads=1
LLAMACPP_TEST_MODEL=gemma4-31b \
  cargo test -p biorouter --test llamacpp_integration -- --ignored --test-threads=1
```

| Test | What it proves |
| --- | --- |
| `chat_completion_roundtrip`, `streaming_completion_works` | The model answers, blocking and streamed. |
| `tool_calling_emits_tool_request` | A structured tool request arrives, parsed by llama-server rather than recovered from text (see the note below the table). |
| `a_bootstrap_sized_prompt_fits_and_still_calls_tools` | A ~28,000-token prompt, the size of Biorouter's real first turn, fits the window and still produces a structured tool request. |
| `a_long_prefill_streams_progress_and_still_answers` | A cold prefill sends `prompt_progress` frames, which keep the idle timeout fed. |
| `concurrent_requests_queue_instead_of_failing` | Two requests at once both succeed; the second waits. |
| `a_request_queued_behind_a_long_generation_does_not_time_out` | A request waiting for the server's one slot waits inside Biorouter and never times out. |
| `a_thinking_turn_streams_its_reasoning_at_either_level` | Normal and Deep both think and answer. |
| `the_sidecar_refuses_unauthenticated_requests` | Without the per-launch key, `/v1/chat/completions`, `/props` and `/v1/models` answer 401; `/health` answers 200. |
| `an_over_window_prompt_is_a_context_error` | An over-long prompt is a context-length error naming both sizes, never a silent cut. |
| `switching_models_restarts_sidecar` | A model switch restarts the server. |

⚠ The provider runs every reply through Biorouter's text recovery before a test sees it, so a
reply that is a whole call written as JSON text (the 2026-10 failure itself) reaches the tests
as a tool request. Since 2026-12-06 the two tool tests above also fail when a tool request
carries the `recovered_from_text` marker, so their pass means llama-server parsed the call
itself. The survey's rows 4 and 5 below still accept a recovered call. In a real chat on the
model, Biorouter's log tells them apart: a recovered call logs `recovered tool calls the model
wrote as text`, with the model and the leak format.

Measured on an Apple M4 Max: on 2026-10-10 at build b11429, Qwen3.8 27B passed 11 of 11 in
450 s. On 2026-12-06 at build b12977, both models passed 11 of 11 starting from an empty model
store, downloads included, Qwen3.8 27B in 484 s and Gemma 4 31B in 564 s; each first launch
was `-hf <spec> --hf-file <file>`. A second run that day, from the cached files and with the
`recovered_from_text` check in the two tool tests, passed 11 of 11 again: Qwen3.8 27B in 372 s
and Gemma 4 31B in 466 s. That second run is the one that shows llama-server parsing both
models' tool calls itself. The binary leaves its last server running when it exits,
because the sidecar manager lives in a static; the next Biorouter process to start a model
reaps it.

### The survey (every model, a report)

[`crates/biorouter/tests/llamacpp_survey.rs`](../../../crates/biorouter/tests/llamacpp_survey.rs)
walks the whole catalog and runs the battery below against each model, writing a Markdown
report as it goes. A model that fails is recorded, never panicked on, so one bad model never
stops the run.

```bash
# Every catalog model (~37 GB of downloads on a first run):
cargo test -p biorouter --test llamacpp_survey -- --ignored --nocapture --test-threads=1

# One model:
LLAMACPP_SURVEY_MODELS=qwen3.8-27b \
  cargo test -p biorouter --test llamacpp_survey -- --ignored --nocapture --test-threads=1
```

- `LLAMACPP_SURVEY_MODELS`: a comma-separated list to limit the run (default: every model).
- `LLAMACPP_SURVEY_OUT`: the report path (default `~/Desktop/llamacpp-survey-report.md`).
- `LLAMACPP_SURVEY_READY_SECS`: how long a download may make no progress (default 8 hours).

Each model is stopped before the next loads, so only one is in memory at a time. Downloads land
in the shared model store (`LLAMA_CACHE` is `OLLAMA_MODELS`, or `~/.ollama/models`) and are
reused by later runs, by the app and by Ollama's own tooling.

## The battery, per model

| # | Dimension | What it checks | Pass criteria |
| --- | --- | --- | --- |
| 1 | **Availability** | The sidecar starts the model, downloading it first if needed | Reaches `SidecarState::Ready`; load time recorded |
| 2 | **Correctness** | "Reply with exactly the word: pong" | The reply contains `pong` |
| 3 | **Thinking off** | The same reply's text | Not empty. With thinking on, a reasoning model can spend a small budget on reasoning and return no text; the warm-up path turns thinking off for this reason |
| 4 | **Tool calling** | A request with a `get_weather` tool | A tool request, not prose (structured, or recovered from a whole-reply JSON call; see the note above) |
| 5 | **Bootstrap-sized prompt** | The same request behind a ~30,000-token system prompt | Still a tool request; prefill rate recorded |
| 6 | **Streaming** | A streamed count to five | More than one chunk, non-empty text |
| 7 | **Speed** | A timed generation | Tokens per second from the reported output tokens |

Reference numbers, measured on 2026-10-10 on an M4 Max with nothing else on the GPU, at build
b11429 (128k window, q8_0 KV cache, thinking off): Qwen3.8 27B prefilled ~31,000 tokens in 156 s and wrote
free text at 18.3 tokens per second; Gemma 4 31B took 238 s and wrote at 16.9. The survey on
2026-12-06 at build b12977, same machine and settings with the CPU busy compiling: Qwen3.8 27B
answered a 37,303-token prompt in 179 s (about 208 tokens per second) and wrote at 20.4; Gemma 4
31B answered 39,096 tokens in 261 s (about 150) and wrote at 21.3. The Qwen3.8 file was the
2026-12-01 upload, which the catalog has pinned since 2026-12-06 (see
[Qwen3.8's uploads](model-catalog.md#qwen38s-uploads)). A machine at the 32 GiB minimum has a
fraction of those GPU cores and will be several times slower.

## Launch flags to expect

The sidecar logs its argv at start (`Starting llama-server (b12977) ...`). Check it against
this list:

- `-m <file>` when the model is cached (the catalog's Hugging Face file first, then a GGUF in
  Ollama's store), and `-hf <spec>` only when nothing is cached. For a catalog model `-hf` is
  followed by `--hf-file <file>`, the file the catalog pins (`Qwen3.8-27B-Q4_K_M.gguf` or
  `gemma-4-31B_q4_0-it.gguf`); without it build b12977 cannot find the Gemma 4 file.
- `--alias <name> --ctx-size <n> --parallel 1 --jinja --no-ui --no-slots --no-mmproj`.
- `--ctx-size` 131072 with at least 48 GiB of GPU-addressable memory, else 65536, unless
  `LLAMACPP_CONTEXT_SIZE` pins it. Never 32768: Biorouter's instructions and tools alone take
  ~31,000-40,000 tokens. After an out-of-memory start the window steps down to 65536 and no
  further.
- `--cache-type-k q8_0 --cache-type-v q8_0` (q4 KV degrades tool calling).
- `--reasoning off`, or `on` with `LLAMACPP_ENABLE_THINKING=true`. Biorouter's own requests
  state thinking per request anyway.
- `--spec-type ngram-simple`, each catalog model's measured default (`LLAMACPP_SPEC_TYPE=none`
  removes it).
- Allowlisted `LLAMACPP_EXTRA_ARGS`, then `--api-key-file <run dir>/<pid>.key`, then
  `--host 127.0.0.1 --port <port>` last.

## Manual GUI checklist

Run with the dev app (`ENABLE_PLAYWRIGHT=true npm run start-gui`, see the `debug-ui` skill; to
drive the same dev GUI from a terminal over the Chrome DevTools Protocol, see
[debugging the dev GUI with agent-browser](../../desktop-ui/agent-browser-debugging.md)):

- [ ] **Provider ordering**: open **Models > Chat models**.
      **Llama Server is first** on the Local tab, before Ollama, and the tabs run Local ·
      Institutional · Public.
- [ ] **Configure**: the Llama Server card saves with no API key and marks the provider
      configured.
- [ ] **Onboarding card**: `LlamaServerInlineCard` lists both catalog models with their sizes
      and a suitability note; *Download and start* shows progress and connects when ready.
- [ ] **Suitability**: the card shows the route's suitability message for this machine. Under
      32 GiB it says the model is below the minimum; on an Intel Mac it says Llama Server has no
      GPU acceleration there. Neither machine is offered a different model.
- [ ] **Switch models**: once configured, Llama Server appears in the model switcher and a chat
      returns a real response.
- [ ] **Status**: `/llamacpp/status` moves from `starting` to `ready`, and the card shows the
      model running.

## Local decision models

Six live runs cover the decision instance and the two Clef models (`clef-27b`, `clef-flash-9b`).
They need the b12977 archive and about 27.5 GB of model and projector downloads, so they wait for
the owner's go-ahead and run with `BIOROUTER_DISABLE_KEYRING=true`. The ignored binary
`cargo test -p biorouter --test llamacpp_decision_live -- --ignored --test-threads=1` holds the
automated parts; each run below says what it checks.

- [ ] **L16, raw servers.** Biorouter's argv on each model: a text and an image decision through
      `/v1/systemone`, a 401 without the key, and `/health` answering without one.
- [ ] **L17, through the API.** `POST /decisions/decide` and `biorouter decide --image` against
      each model: a `noul`, a `choice` and a `score` question, one and four images, a state over
      the window (Biorouter's own sentence), five images (refused before sending), and a cold
      first call inside the first-call timeout. Record the per-image token cost and the image
      limits; they are estimates until then (1,024 tokens, 4 images of at most 4 MiB).
- [ ] **L18, beside a chat model.** Qwen3.8 27B as the chat model and Clef as a monitor: the
      monitor fires at turn boundaries while the chat model answers, a chat model switch leaves
      the decision instance running, and quitting reaps both children.
- [ ] **L19, install.** Clef-Flash 9B from Models › Decision models › **Install…**, ending in a
      check where Decide and Image both pass.
- [ ] **L20, a changed file.** One byte changed in a copy (same size, new mtime): refused with its
      sentence for a decision model and for a freshly downloaded `qwen3.8-27b`; a `qwen3.8-27b`
      file from before the verified record warns on its row and keeps working; **Download again**
      restores both.
- [ ] **L21, speed.** Prefill at 1k, 4k and 16k tokens for each model, idle and while the chat
      model generates. The timeouts (Clef 27B 120 s, first call 600 s; Clef-Flash 9B 60 s and
      300 s) are estimates from Qwen3.8 27B's prefill until this run sets them.

## Security invariants

Each is enforced in code and covered by a unit test. Do not regress them:

- **The server needs a key.** Every launch generates a fresh random API key, writes it to a
  file only the user can read, and passes it with `--api-key-file`. The loopback bind alone was
  not enough: llama-server reflects any `Origin` in its CORS answers, so any web page the user
  opened could drive the model, and `/props` leaks the user's home directory.
- **`LLAMACPP_EXTRA_ARGS` is an allowlist** (`ALLOWED_EXTRA_FLAGS`, plus `--spec-*` without the
  flags that load or download a draft model). It replaced a blocklist that missed `--tools`,
  which turns on llama-server's built-in shell and file tools for any caller. Flags are matched
  the way llama.cpp parses them: `_` becomes `-` in a `--` flag, `--flag=value` is split, and a
  argument arity and value-token shape are checked. Missing or flag-shaped required values
  are rejected; `--flash-attn` values get an explicit enum check. Most numeric and range
  constraints remain for llama-server to validate. Flags a newer build adds are refused until
  someone adds them on purpose; build b12977 added `--connect` and `--connect-code` (a
  peer-to-peer tunnel through a `llama-connect` program the app does not ship),
  `--allow-unauthenticated-tools`, `--ui-agent` and two switches that let the server fetch
  private network addresses, and the tests name each of them.
- **The bind and the key file come last** in the argv, after the user's arguments, as a second
  layer behind the allowlist.
- **The child's environment is scrubbed.** Every `LLAMA_*` variable (llama-server reads most
  flags from `LLAMA_ARG_*`) and every Hugging Face token is removed; only `LLAMACPP_HF_TOKEN`
  reaches the server, as `HF_TOKEN`.
- **Raw Hugging Face specs are validated** (`validate_raw_hf_spec`): only `owner/repo[:QUANT]`
  with `[A-Za-z0-9._-]`, no `..`, whitespace or flag-shaped values, so nothing reaches
  `llama-server -hf` or the cache layout that could escape it.
- **The pinned binary is verified.** `ui/desktop/scripts/fetch-llama-server.js` checks every
  downloaded archive and the license against pinned SHA-256 digests before extracting, and
  refuses an archive with no pinned digest.
- **`LLAMACPP_EXTERNAL_HOST`** rejects schemes other than `http` and `https`, and warns loudly
  when pointed at a host that is not this machine, because the whole conversation is sent there.
- **The decision instance is always the bundled one.** It ignores `LLAMACPP_EXTERNAL_HOST` and
  `LLAMACPP_EXTRA_ARGS`, binds loopback with its own key file, and is the only reason
  `llamacpp_decision` can be Private from metadata alone.
- **Downloaded files match their pins.** A file Biorouter downloaded is refused when its SHA-256
  differs from the catalog's (`llamacpp_verify.rs`); only a file found before the record existed
  keeps working, with a warning on its row.

## Related documentation

- [Llama Server model catalog](model-catalog.md): the two models, the launch order, and the
  context, request and thinking policy this checklist verifies.
- [Environment variables](../../configuration/environment-variables.md): the `LLAMACPP_*` and
  `BIOROUTER_LLAMACPP_BIN` settings this checklist sets.
- [Choosing a model provider](../../getting-started/choosing-a-model-provider.md): where Llama
  Server sits among the local, institutional and commercial providers.
- [Ollama provider](../ollama/README.md): the other local provider, which serves the same two
  models.
- [Debugging the dev GUI with agent-browser](../../desktop-ui/agent-browser-debugging.md): how
  to drive the dev app for the manual GUI section.
