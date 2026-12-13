# How the coding-agent providers work

> **What this is.** The mechanism behind the two subscription-billed providers — what each one
> spawns, which models each offers (read live from each CLI) and the CLI version each of those
> needs, how the CLI is updated, where each vendor's
> credential lives and who reads it, how the CLI is located without spawning anything, how a
> BioRouter conversation becomes one prompt, how a turn streams and its tool calls are mirrored into
> the transcript, and how usage is accounted for a turn that billed no tokens.
> **Status:** Current.
> **Audience:** developers working on the provider layer, and maintainers verifying the
> integration.

Every other provider in BioRouter is an HTTP client: a base URL, a credential, a request. These
two are not. `claude_code` and `codex` spawn a coding-agent CLI that the **user** installed and
signed in to, and that CLI resolves its own credential and bills the user's own plan. BioRouter
never sees, stores, brokers, proxies or transmits the credential — it starts a process. That one
fact drives every design decision on this page, and the reasoning for why it is also the
compliance boundary is on [the compliance page](compliance.md).

## The two providers

| | Claude Code | Codex |
| --- | --- | --- |
| Registry id | `claude_code` | `codex` |
| Display name | **Claude Code** | **Codex** |
| Executable | `claude` | `codex` |
| Config key naming the executable | `CLAUDE_CODE_COMMAND` | `CODEX_COMMAND` |
| Surface driven | `claude -p` (headless) | `codex app-server` (JSON-RPC over stdio) |
| Default model | `claude-opus-5-5`, or the CLI's own default when Claude Code does not offer it | `gpt-6.2-sol`, or the account's own default when Codex does not offer it |
| Advertised models | Read live from the CLI's answer to the `initialize` control request (see [the live model list](#the-live-model-list)). The built-in fallback, from `claude` 2.1.323 and 2.1.337: `claude-opus-5-5`, `claude-fable-5-2`, `claude-sonnet-5-5`, `claude-haiku-5-5`, 1,000,000 each except `claude-fable-5-2`, which is held at 200,000 until a real turn measures it (see [the context window](#the-context-window-each-model-gets)). A listed model Biorouter has no window for gets 200,000. All accept images. | Read live from the CLI's `model/list` for the signed-in account (see [the live model list](#the-live-model-list)). The built-in fallback from `codex-cli` 0.177.4 includes `gpt-6.3-astra`, `gpt-6.2-sol`, `gpt-6.2-astra`, `gpt-6.1-terra`, `gpt-6.1-sol`, `gpt-6-astra`, `gpt-6-sol`, `gpt-6-luna` and `gpt-5.6-luna`. Biorouter assigns each a 258,400-token window. All list image input. |
| Unlisted models | Accepted — a user may type an alias such as `sonnet` by hand | Accepted |
| Vendor documentation | [Claude Code headless mode](https://code.claude.com/docs/en/headless) | [Codex CLI](https://developers.openai.com/codex/cli) |
| Privacy tier | `Public`, not `runs_locally` | `Public`, not `runs_locally` |
| Turn timeout | None by default. `BIOROUTER_CODING_AGENT_TURN_TIMEOUT_SECS` sets one. | None by default. `BIOROUTER_CODING_AGENT_TURN_TIMEOUT_SECS` sets one. |

> **A note on the name.** The provider is shown as **Claude Code**, which is a deliberate deviation
> from Anthropic's Agent SDK branding guidelines: those permit "Claude Agent", "Claude", or
> "*product* Powered by Claude", and list "Claude Code" and "Claude Code Agent" as not permitted for
> a third-party product label. BioRouter shipped it as "Claude Agent" first for exactly that reason
> and changed it on the maintainer's instruction, because it is what users of this tool actually
> call it. It is recorded here so a future reader knows it was a decision rather than an oversight.
>
> Only the label changed. The registry id stays `claude_code` because BioRouter's pricing table keys
> on it, and a rename there would re-open the fabricated-pricing bug described under
> [usage accounting](#usage-accounting-for-a-turn-that-billed-no-tokens). Both the label and the id
> are pinned by unit tests, so neither drifts silently.

The model lists are advertised as concrete ids rather than the CLIs' `sonnet`/`opus` aliases.
An alias has no entry in `MODEL_CONTEXT_WINDOWS`, so it would silently take the 128k default and
the settings UI would display the wrong context window for a 1M-token model. Both spellings work
when a user types one. The authoritative lists are each CLI's own answer, with the fallbacks in
[`crates/biorouter/src/providers/claude_code.rs`](../../../crates/biorouter/src/providers/claude_code.rs)
and [`crates/biorouter/src/providers/codex.rs`](../../../crates/biorouter/src/providers/codex.rs)
(`BUNDLED_MODELS` in each), not on this page.

## Which models you can pick depends on the CLI version

Both catalogues track the vendor's current lineup, and the newest models in each need a recent CLI.
The floors are the vendor's, not BioRouter's:

| Model | Minimum CLI | Listing or older CLI error |
| --- | --- | --- |
| `claude-opus-5-5` (the default) | `claude` **2.1.280** | The `claude_code_version_too_old` 400, naming 2.1.280. Not captured for this model, because the CLI used for the 2026-09-25 probe was signed out; the shape is the one Fable 5.1 produced on 2.1.235: `400 Claude Code 2.1.235 does not support this model; version 2.1.251 or newer is required. Run 'claude update', or update the Claude desktop app, then try again.` |
| `claude-fable-5-2` | `claude` **2.1.321** | The same 400. |
| `claude-sonnet-5-5`, `claude-haiku-5-5` | `claude` **2.1.284** and **2.1.293** | The same 400. Both answered on `claude` 2.1.321 (2026-11-12), each with a 1,000,000 window and 128,000 output. |
| `gpt-6.3-astra` | Unverified | Listed as the CLI's default by `codex-cli` 0.177.4 on 2026-12-13. |
| `gpt-6.2-sol` (Biorouter's preferred Codex model), `gpt-6.2-astra`, `gpt-6.1-terra`, `gpt-6.1-sol` | Unverified | All four were listed by `codex-cli` 0.174.0 on 2026-12-05. |
| `gpt-6-astra` | `codex-cli` **0.153.4** | `The 'gpt-6-astra' model requires a newer version of Codex. Please upgrade to the latest app or CLI and try again.` |
| `gpt-6-sol`, `gpt-6-luna` | `codex-cli` **0.156.1** | `The 'gpt-6-sol' model is not supported when using Codex with a ChatGPT account.` BioRouter adds the floor and the update command, because this sentence does not say that an update fixes it. |

The Claude Code floors are from Anthropic's model-configuration page (2026-11-17). A CLI older than
a model's floor also leaves the model out of its own list, so the picker follows the installed CLI
and **Update** (see [updating the CLI](#updating-the-cli)) is what brings a newer model in.

BioRouter surfaces that text **verbatim** and stops the turn. It does not quietly retry on an older
model: the vendor's message names the fix, and answering from a model you did not pick is worse
than an error you can act on. The one case where the vendor's message does *not* name the fix is
the last row. On codex-cli 0.153.4, Sol and Luna are refused with the same sentence Codex uses for
a model your account can never select, so on that refusal, and only for those models, BioRouter
appends a sentence naming the 0.156.1 floor, `codex --version` to check it, and
`npm install -g @openai/codex@latest` to update. Any other failure on those models reads exactly as
the vendor wrote it.

The gate is per model, not per catalogue. On the older CLIs probed, every model without a row here
still works. `codex-cli` 0.153.4 still lists the three 5.6 models, which answered on it on
2026-09-08. `claude` 2.1.266 still recognizes Fable 5.1, Sonnet 5 and Haiku 4.5 by name, though not
Opus 5.5. Those three left the picker on 2026-12-05 (see below) and still run when named.

> **Note.** The sources for the Fable 5.1 floor have moved. The API's own 400 on 2.1.235 named
> 2.1.251 (measured 2026-09-08). Anthropic's model-configuration page said v2.1.255 on that date and
> says v2.1.257 now, which is also the version whose changelog added the model. The table gives the
> highest of the three, because a CLI at that version is certain to work.

Aliases still work. The CLI's own list says where each lands, as a row's `value` and
`resolvedModel`. On 2.1.323 and 2.1.337 (2026-12-05): `default` and `opus` resolve to
`claude-opus-5-5`, `claude-fable-5-2[1m]` (signed in) or `fable` (signed out) to `claude-fable-5-2`,
`sonnet` to `claude-sonnet-5-5`, and `haiku` to `claude-haiku-5-5`. Earlier CLIs moved them: on
2.1.280 `fable` meant `claude-fable-5-1`, `sonnet` `claude-sonnet-5` and `haiku`
`claude-haiku-4-5`, and from 2.1.219 through 2.1.279 `opus` meant `claude-opus-5`.

BioRouter lists and sends the resolved id, never the value. A value can be an alias that moves when
the CLI's alias map moves (`sonnet`), or a variant that can bill usage credits
(`claude-fable-5-2[1m]`), and BioRouter does not parse it to tell which. A value is kept as an alias
of its row, so a typed `opus` still runs as typed and BioRouter finds its row to size the window and
the effort. Advertising concrete ids is the context-window decision above, not a claim that aliases
are unsupported.

> **Why Fable 5.1, Sonnet 5 and Haiku 4.5 left the picker.** The Claude Code CLI no longer offers
> them: neither 2.1.323 nor 2.1.337 lists them, signed in or out (2026-12-05), and the picker is the
> CLI's own list. Anthropic still serves all three, so they stay usable: a chat bound to one keeps
> its model, a typed id still runs, each keeps its window (1,000,000, 1,000,000 and 200,000), and a
> failure on one gets no "not one of the models" hint (`CLAUDE_CODE_LEGACY_MODELS`).

> **Why `claude-opus-5` left the picker.** Anthropic now lists Opus 5 as a legacy model,
> superseded at the same tier by Opus 5.5, which also costs less ($4 input and $20 output per million
> tokens, against $5 and $25). It is still served until at least 2027-07-24, so typing
> `claude-opus-5` by hand keeps working. That is also the way to get an Opus model on a CLI older
> than 2.1.280, which cannot run Opus 5.5.
>
> **Why the default moved from Fable 5.1 to Opus 5.5.** Opus 5.5 is what Claude Code itself defaults
> to for Pro, Max, Team, Enterprise and API accounts from 2.1.280. Anthropic's model-configuration
> page also says Fable is not the default on any plan, and that Fable usage can bill to usage credits
> rather than to plan limits, depending on plan and seat tier. Under `claude -p`, which is how
> BioRouter drives the CLI, Claude Code never asks before billing those credits. A provider built to
> use your subscription should not start every new chat on the model most likely to spend credits
> you did not choose to spend. Fable is still the most capable model in the catalogue, and it is
> still in the picker.

> **Why `claude-sonnet-4-6` is no longer advertised.** A bare `claude-sonnet-4-6` gets a
> **200,000**-token window on a Max plan, not the 1M this table used to claim: the million needs
> the `[1m]` suffix *and* usage credits. Taking the id out of the **picker** did nothing for the
> window of a typed `claude-sonnet-4-6`, whose gauge kept reading 1M, because the window came from
> `MODEL_CONTEXT_WINDOWS` in [`crates/biorouter/src/model.rs`](../../../crates/biorouter/src/model.rs),
> which is keyed by model name alone: the anthropic, Bedrock and Databricks providers serve that id
> at a genuine 1M, and one shared entry cannot say "1M there, 200k here". Since 2026-12-06 the
> window is a per-provider fact: Claude Code states its own 200,000 for a typed `claude-sonnet-4-6`
> and `claude-opus-4-6` (see [the context window](#the-context-window-each-model-gets)), and the
> registry keeps the 1M the other providers serve. `claude-fable-5` left for a duller reason: a
> newer Fable supersedes it at the same tier, and it too remains usable by hand.

On the Codex side the picker is now the account's own list, so an id leaves it when Codex stops
listing it. On `codex-cli` 0.174.0 (2026-12-05) `gpt-5.6-sol` and `gpt-5.6-terra` are hidden, with
`upgrade` pointers to `gpt-6.2-sol` and `gpt-6.1-terra`. They still run when typed or when a saved
chat names them (`CODEX_LEGACY_MODELS`), and a failure on one gets no "not among the models" hint.
Four ids left the picker earlier:

- `gpt-5.3-codex-spark` is **retired**. OpenAI announced it on 2026-09-11, and by 2026-09-25 it was
  gone from `model/list` on `codex-cli` 0.153.4 and 0.157.0, even with hidden models included. A
  turn on it fails with `400 The 'gpt-5.3-codex-spark' model is not supported when using Codex with
  a ChatGPT account`. It was the only text-only model either catalogue carried, so every advertised
  model now accepts images.
- On 2026-09-25, both Codex CLIs listed `gpt-5.5` as a legacy model and advertised its
  2026-10-14 Codex retirement, with `gpt-5.6-sol` as its replacement. At the time, the legacy id
  still ran by name. The OpenAI API provider lists `gpt-5.5` separately.
- `gpt-5.4` and `gpt-5.4-mini` have **left Codex**, with `gpt-5.6-terra` and `gpt-5.6-luna` as the
  Codex replacements. A turn on one fails with the same
  `not supported when using Codex with a ChatGPT account` 400. Only Codex dropped them; both are
  still active on the OpenAI API provider.

In the 2026-09-25 probe, Codex refused `gpt-6-terra` with the same 400. The later `gpt-6.1-terra`
is in the current list. Earlier checks recorded two models hidden from the ordinary
`model/list`. Codex uses `codex-auto-review` to review approvals and `gpt-reserve` as the
metered fallback for a plan whose allowance has run out.

The Codex fallback list comes from a signed-in `codex-cli` 0.177.4 listing on 2026-12-13.
Codex returned `gpt-6.3-astra` as its own default, followed by the eight models in the same order
as the 0.174.0 capture. Biorouter still puts `gpt-6.2-sol` first when it is offered and preserves
explicit selections. The [0.177.4 fixture](../../../crates/biorouter/tests/fixtures/coding_agent/codex/model-list-0.177.4-signed-in.json)
holds the listing result, and a test checks the bundled rows against it.

To refresh the fallback for a new release, install the release into a throwaway folder. Run
`codex app-server --strict-config` with an isolated `CODEX_HOME` that links only a signed-in
`auth.json`. Send `initialize`, `initialized`, `account/read` and `model/list` with
`includeHidden: false`. Check that the account is signed in and end the capture before starting
a thread or turn. Save only the `model/list` result in a new versioned fixture, leaving out
access programs, account, identity and path fields. Update `BUNDLED_MODELS` and the fixture test to match the
capture. Keep `CODEX_DEFAULT_MODEL` at Biorouter's preferred model unless that preference changes.

The Claude Code fallback list was read on 2026-12-05 from `claude` 2.1.337 signed in and from 2.1.323
and 2.1.337 signed out, by sending the `initialize` and `list_models` control requests; all three
answers give the same four models. The rows and their order are those answers merged by resolved
id, and the files `initialize-2.1.337-signed-in.json`, `initialize-2.1.337-signed-out.json` and
`list-models-2.1.323.json` under `crates/biorouter/tests/fixtures/coding_agent/claude/` hold the
answers' `models` and nothing else; a test holds the list and the files together. To refresh them
from a new release: install it into a throwaway folder (never over the person's own install), point
`CLAUDE_CONFIG_DIR` and `HOME` at throwaway folders (signed out, or signed in to a throwaway
login), start it with the listing arguments under [the live model list](#the-live-model-list), send
`initialize`, keep only the `models` array (no `@` may remain), replace the files, then update
`BUNDLED_MODELS` and `CLAUDE_CODE_DEFAULT_MODEL` until the tests pass.

The earlier catalogues were measured on 2026-09-25. For Codex, `codex-cli` 0.153.4 and 0.157.0
(the npm `latest` that day) were each asked for `model/list`, and each GPT-6 id was run once with
`codex exec`. For Claude Code, the CLI on this machine was signed out, so no turn could run; what
was measured is whether `claude` 2.1.266, 2.1.275 and 2.1.280 recognize each id, together with the
model catalogue each binary carries. The earlier round, on 2026-09-08 against `claude` 2.1.235 and
2.1.260, did run a turn per id, and the Sonnet 5, Haiku 4.5 and Fable 5.1 windows are the ones the
CLI reported back in `modelUsage` then. The current windows were measured on 2026-12-06; see
[the context window](#the-context-window-each-model-gets).

`model/list` carries no context-window field. In the 2026-09-25 checks, the Codex backend's model
catalogue cached by `codex-cli` 0.157.0 gave a ChatGPT sign-in a working window of 272,000 tokens
(with a maximum of 872,000). Codex used 95% of the working window and reported 258,400 on the
tested turns. Biorouter uses that 258,400-token window across Codex models to size compaction and
display context usage. The 0.177.4 capture measured discovery only. Before the 2026-09-25
change, Biorouter used the 1,050,000-token API window for Codex, so it could exceed the Codex
window while the gauge read a quarter full. A limit you set with `BIOROUTER_CONTEXT_LIMIT` still
wins. The shared `MODEL_CONTEXT_WINDOWS` registry carries the OpenAI API model limits.

### The context window each model gets

The Claude Code list carries no window either, so the window is BioRouter's, from
`claude_code_context_window` in `claude_code.rs`: the provider's own entry in `CLAUDE_CODE_WINDOWS`,
else the id's `MODEL_CONTEXT_WINDOWS` row, else 200,000 for an id with no row (a model the CLI lists
before BioRouter has heard of it), never the global 128,000 or a family pattern's guess. A typed
alias such as `opus` is sized as its row's id. A name written with the CLI's `[1m]` suffix asks the
CLI for the million-token context and is sized at the registry's window for the id before the
suffix. A limit you set with `BIOROUTER_CONTEXT_LIMIT` still wins. `CLAUDE_CODE_WINDOWS` can only
lower a registry window, which a test holds, so it can make compaction come sooner but never later.

| Model | Window | Evidence |
| --- | --- | --- |
| `claude-opus-5-5` (the default) | 1,000,000 | The CLI states it for the plain id, and its own picker runs the plain id for `default` and `opus`. Its baked catalogue and Anthropic's model page agree. The real turn was refused on 2026-12-06 (below). |
| `claude-sonnet-5-5`, `claude-haiku-5-5` | 1,000,000 | A real turn each on `claude` 2.1.321 (2026-11-12), reported in `modelUsage`. The CLI states the same. |
| `claude-fable-5-2` | 200,000, held until a real turn measures it | The CLI states 1,000,000 for the plain id, and Anthropic documents 1,000,000. See below. |
| `claude-sonnet-4-6`, `claude-opus-4-6`, typed by hand | 200,000 | The CLI states 200,000 for the plain id and 1,000,000 only for the `[1m]` value. For `claude-sonnet-4-6`, a real turn reported 200,000 on 2026-09-08. |

**How they were measured.** On 2026-12-06, `claude` 2.1.337 signed in to a Max plan was started
with a turn's isolation flags and `--model <id>`, sent `initialize` and then the `get_context_usage`
control request, and never a prompt, so no usage was spent. It answers with the window it compacts
at (`rawMaxTokens`). As controls it gave the 200,000 a real turn reported for a plain
`claude-sonnet-4-6` and the 1,000,000 real turns reported for Sonnet 5.5 and Haiku 5.5.

The window a turn really runs at is the `modelUsage.contextWindow` the CLI reports in the turn's
result, so the default model's window is also to be read from one real turn. That turn could not
run on 2026-12-06: the account's weekly limit refused it (HTTP 429). The ignored test
`one_turn_reports_the_window_of_the_default_model` in `crates/biorouter/tests/claude_code_model_list_live.rs`
runs it through BioRouter's own turn path and fails unless the reported window equals BioRouter's.
`the_cli_states_the_window_biorouter_uses_for_each_listed_model` in the same file repeats the
statement check for every listed model, with no prompt.

⚠ **Why Fable 5.2 is held at 200,000.** The CLI's own picker runs Fable as `claude-fable-5-2[1m]`,
while BioRouter sends the plain `claude-fable-5-2` so that nothing bills usage credits by surprise.
The CLI also reports 200,000 for any larger window once the account's long-context credits are
blocked (read from the code of `claude` 2.1.337), so its statement alone does not show what a plain
Fable turn gets. Sizing Fable too small
only makes compaction come early; sizing it too large would send prompts the CLI cannot take. Run
the turn test with `BIOROUTER_LIVE_CLAUDE_TURN_MODELS=claude-fable-5-2` (a real Fable turn, which can
bill usage credits under `-p` without asking), and raise the entry only when it reports 1,000,000.

## The live model list

Codex's picker reads the signed-in account's own `model/list` from `codex app-server`
after `initialize`, `initialized` and the `account/read` subscription check. Claude Code's picker
reads the CLI's answer to the `initialize` control request on its stream-json input (see
[how Claude Code lists its models](#how-claude-code-lists-its-models)). Every surface asks the same
shared catalog
([`crates/biorouter/src/providers/coding_agent/catalog.rs`](../../../crates/biorouter/src/providers/coding_agent/catalog.rs)):
the Settings model picker, the default worker picker, Crew's task picker, `biorouter configure` and
`GET /coding_agents/{provider}/catalog`. A provider says it reads its list this way with
`ProviderMetadata::live_model_catalogue`, which `codex`, `claude_code` and `github_copilot` set,
and a saved
profile of either reads its list the way its provider does; nothing branches on a provider's name
any more.

- **One read per CLI.** An answer is kept per binary file identity (its canonical path, size,
  times and inode) and profile home, and each later read also compares the CLI's `--version` line,
  asked within 2 seconds. A new or updated CLI is therefore asked again at once. An unchanged one
  serves its stored list, and once that list is 15 minutes old it is asked again in the background.
  The last signed-in list is kept on disk under the state folder, in
  `provider-catalogs/coding-agents/`, so a fresh daemon or a `biorouter configure` process starts
  from it.
- **One process at a time.** Several pickers opening at once share one listing request per
  CLI. A picker waits at most 3 seconds, then shows the list it already has with a note saying the
  CLI is still listing its models; the read finishes in the background (bounded at 15 seconds) and
  an open desktop picker updates when the new list arrives. In **Switch models**, choose
  **Refresh models** beside **Model** to check the selected CLI or profile immediately. Your
  selected model stays in place while Biorouter checks.
- **Signed out.** The picker shows the list from the last sign-in, or the built-in list, with one
  line saying which. This also holds when a stored list goes stale and the refresh behind it finds
  the CLI signed out: from then on that list is shown as the last sign-in's, never as the
  account's own. A signed-out answer is never stored as a list. After signing in, press **Check
  again** on the agent's row: the check sees the sign-in and the next picker opens on the
  account's own list.
- **A refresh that does not list is not repeated at once.** When a refresh finds the CLI signed
  out, finds an account Biorouter refuses, or fails (an older CLI that answers neither listing
  request, or one that stays silent for 15 seconds, 12 for Claude Code), Biorouter remembers that answer for that binary and version for one
  minute, in memory only. Pickers inside that minute show it at once, without asking the CLI for
  its list again or waiting for it, and the status check does not start another refresh. A stale
  list whose refresh failed is still shown as the account's list. Asking again with
  `?refresh=true`, a successful list, an update, a turn that fails on its account or model, or a
  sign-in the status check sees ends the minute early.
- **Rows.** Hidden rows stay hidden. A row with an `upgrade` pointer is shown and marked
  **Older**, and Codex's own default is marked when it is not first. Only the model rows are kept:
  nothing about the account is stored or served.
- **Not offered.** When Codex does not list `gpt-6.2-sol` for the account, or Claude Code does
  not list `claude-opus-5-5`, the CLI's own default comes first, with a line saying so. A saved
  selection stays selected whatever the list says.
- **API key sign-in.** An API-key account is refused as before; the list says why rather than
  showing it as the account's own.

`GET /coding_agents/status` also starts a background refresh for each installed, signed-in CLI
whose stored list is out of date and whose last refresh did not just fail, so the picker usually
opens on a fresh list.
`GET /coding_agents/{provider}/catalog?refresh=true` asks the CLI again whatever is stored.

### How Claude Code lists its models

The Claude Code CLI answers two control requests with the models the account may use: `initialize`,
which every Agent SDK version sends first (its `supportedModels()` reads the answer), and
`list_models`, which later SDKs added. Both were measured on 2.1.323 and 2.1.337, signed in and
signed out, answering in about half a second.
[`claude_code/model_list.rs`](../../../crates/biorouter/src/providers/claude_code/model_list.rs):

- runs the CLI's own `auth status` first, uncached, so an API-key account is refused and a
  signed-out CLI is not asked for a list;
- starts the CLI the way a turn does (the resolved binary, the augmented `PATH`, the profile, the
  credential scrub) with `-p --input-format stream-json --output-format stream-json --verbose
  --setting-sources "" --strict-mcp-config --tools "" --no-session-persistence`, in a new empty
  folder. Never `--bare`, `--model` or `--mcp-config`;
- writes `initialize`, and only when that is refused or carries no models, `list_models`. It never
  writes a `user` message, so nothing reaches a model and no usage is spent;
- closes stdin once answered, gives the CLI 2 seconds to leave and then stops it. A CLI that
  answers neither request within 12 seconds is stopped at once, and the built-in or last list is
  shown;
- reads the answer into a type that holds `models` and nothing else. The `initialize` answer also
  carries an `account` object (on a signed-in CLI, the email address and organization); it is never
  read, stored, logged or returned. A failure logs the response's subtype and the CLI's own error
  text, cut to 200 characters, never the line itself.

Each row becomes a model by its `resolvedModel`. Rows with the same id merge, every `value` becomes
an alias of the merged row, the row whose value is `default` marks the CLI's own default, and the
display name is the first one from a row that is not `default` ("Opus", not "Default
(recommended)"). A row with no `resolvedModel` is left out and its value logged once; if none is
left, the answer counts as no answer. A row that says `supportsEffort: false` gets no `--effort` on a
turn (see [thinking effort](#thinking-effort-climbs-the-clis-own-ladder)).

A turn that fails on a model the list lacks adds one sentence to the CLI's own error: the models
the CLI lists, that `claude` accepts an unknown name with only a warning, and that a newer model
needs Claude Code updated. That failure, and a turn that fails on its account, also mark the list
out of date so the next picker asks the CLI again.

### Updating the CLI

Newer models arrive with newer CLIs, so Biorouter can run the vendor's own updater
(`codex update`, `claude update`; each decides for itself whether it was installed by npm,
Homebrew or its own installer). There are three ways in, and all three run
[`coding_agent/update.rs`](../../../crates/biorouter/src/providers/coding_agent/update.rs):

- the **Update** button on the agent's row in Settings and onboarding;
- `POST /coding_agents/{provider}/update`;
- the `extensionmanager__update_coding_agent_cli` tool, which a chat calls when a model the person
  asked for is missing from the list.

Each one needs a person. The route asks the user-action proof, and refuses a request carrying only
the daemon secret with a sentence. The tool parks a proof-backed approval card naming the command,
the binary and its version, so neither Auto mode, "Always allow" nor a Claude Code or Codex chat's
own approval can grant it (the tool reaches a coding-agent child through the bridge, but its card
is parked on Biorouter's side). On a `biorouter serve` daemon, where no person can prove anything,
the tool is withheld from the roster and the button is disabled with its reason.

The updater runs for at most 5 minutes in its own process group. Stop, a closed request or the
timeout ends the whole group. Afterwards Biorouter reads `--version` again, marks the stored list
out of date and reads the list again, and the result names the version before and after.

## Where each credential lives, and who reads it

BioRouter reads neither. It asks each CLI what state the CLI believes it is in.

| | Claude Code | Codex |
| --- | --- | --- |
| Credential store on macOS | The **Keychain**, service `Claude Code-credentials` | `~/.codex/auth.json` |
| Credential store elsewhere | `~/.claude/.credentials.json` (Linux and Windows only) | `~/.codex/auth.json` |
| Override for the store's location | `CLAUDE_CONFIG_DIR`. On macOS it also keys the Keychain item: `Claude Code-credentials-<first 8 hex digits of the SHA-256 of the folder path>` | `CODEX_HOME` |
| How BioRouter reads the state | `claude auth status`, which emits JSON | Reads **only** the `auth_mode` field of `auth.json`, then cross-checks liveness with `codex login status` |
| The subscription value | `authMethod` is `claude.ai` | `auth_mode` is `chatgpt` |

A second account of either agent is a folder Biorouter keeps under
`provider_profiles/native/<account id>`, given to the child as `CLAUDE_CONFIG_DIR` or
`CODEX_HOME`. Those two variables are set in one file only, `coding_agent/env.rs`, which also
removes every variable that could let an account's child sign in as another account (the
federation, workload identity and token-endpoint variables the vendor research found, and
`CLAUDE_SECURESTORAGE_CONFIG_DIR`). A Claude Code account's child reads an empty
`<folder>/anthropic` as `ANTHROPIC_CONFIG_DIR`, so a Console profile in `~/.config/anthropic`
cannot sign it in. A Codex turn runs in a throwaway `CODEX_HOME` that links only the account's
`auth.json`; when the turn ends, a token Codex refreshed inside it is copied back to the account's
file, only if it is a newer ChatGPT sign-in of the same account and the account was not signed out
in the meantime. Moving Biorouter's data folder signs macOS Claude Code accounts out, because the
Keychain item is named after the folder path.

The macOS detail matters when debugging: on a Mac there is no `~/.claude/.credentials.json` to
inspect, so its absence says nothing about whether the user is signed in. Codex's `auth.json` is
read for one field and no others — not touching the tokens is what makes "credentials never pass
through BioRouter" a property of the code rather than an intention. For a turn, BioRouter points
`CODEX_HOME` at an ephemeral directory containing only a filesystem link to that `auth.json`.
Codex therefore retains subscription authentication without loading the user's `config.toml` or
its personal MCP servers.

## Finding the CLI without spawning anything

Three questions are deliberately kept apart, because they cost very different amounts:

| Question | Cost | Where it is asked |
| --- | --- | --- |
| Where is the binary? | A few `stat` calls | `resolve_binary`, called from each provider's `from_env` |
| Which version is it? | One process spawn, or none while a recent answer is kept | `probe`, called from the HTTP route and the CLI |
| Is the user signed in, and to what? | One process spawn or one file read, or none while a recent answer is kept | `probe`, and `probe_native_profile_auth` for a named profile |

⚠ **The split is load-bearing.** `GET /config/providers` constructs **every** configured
provider under a three-second timeout in order to sample its tier and affiliation. A `from_env`
that spawned `claude auth status` would slow — or time out — the whole settings page, so nothing
in the spawning half may be reached from it. The probe's own ceiling is 20 seconds, which is
generous on purpose: a cold `claude` start measured about 3.5 seconds on a warm dev machine, and
the first run after an update can be slower.

One sign-in check does reach `GET /config/providers`: a named profile's (such as
`claude_code@work`). Its row is configured only while its own account home is signed in, so the
route asks `probe_native_profile_auth` for each named profile on every call. The default Claude
Code and Codex rows still spawn nothing there.

**What a probe found is kept for a short while** (`discovery.rs`), because the interface reads
these routes in bursts: `GET /config/providers` asks every named profile's sign-in on every call,
and the Models pages read `GET /coding_agents/status` on every mount. An answer is kept per CLI,
question (version or sign-in), binary and account home. A ready answer (a version line, a
subscription sign-in) stands for 30 seconds (`PROBE_SETTLED_FOR`) and anything else for 5 seconds
(`PROBE_UNSETTLED_FOR`), counted from when the CLI answered, and callers asking the same question
at the same time share one process.

- Only two readers may take a kept answer (`Freshness::Recent`): `GET /coding_agents/status`
  without `refresh`, and `probe_native_profile_auth`.
- Every other caller asks the CLI now (`Freshness::Now`): `probe`, `probe_all`, `probe_auth`, the
  provider's own credential check, the Models page's checks and the model list. What it finds
  replaces the kept answer.
- `GET /coding_agents/status?refresh=true` (a person's **Check again**) drops every kept answer
  for both CLIs, named profiles included, and asks now. An update from Biorouter (`update.rs`)
  drops what was kept for that CLI.
- A sign-in, sign-out or removal Biorouter makes for a stored account (`accounts::invalidate`)
  drops what was kept for that account's folder only (`forget_account_probes`), so the provider
  list does not offer a folder just signed out as signed in. The main account's answers and every
  other folder's stand.
- No privacy gate reads these answers: a provider's tier comes from `Provider::tier()`.

The cost is a short delay for a change made outside Biorouter: a sign-in shows up to 5 seconds
late on a page that opens, a sign-out after a ready answer up to 30 seconds late, and either at
once on **Check again**.

Resolution uses BioRouter's augmented search path (`SearchPaths`, with the npm prefixes added)
rather than a bare `Command::new("claude")`. The reason is a real failure mode: `biorouterd` is
launched by the Electron main process with a `PATH` of roughly `<dir of biorouterd>:<inherited>`,
and a GUI app's inherited `PATH` on macOS excludes `/opt/homebrew/bin`, `~/.local/bin` and every
npm prefix — so the naive spawn reports "not installed" on a machine where the user's terminal
finds the binary instantly. A path the user pins in `CLAUDE_CODE_COMMAND` or `CODEX_COMMAND`
wins outright, which is the escape hatch for the toolchain managers `SearchPaths` does not know
about; see [installing and signing in](installing-and-signing-in.md#when-biorouter-cannot-find-the-binary).

The child also gets the augmented `PATH`, not just the resolved absolute path: both CLIs shell
out to `git`, `ripgrep` and `node` on their own account, and `codex` in particular is an npm shim
that execs a sibling native binary.

## What each provider actually runs

### Claude Code: `claude -p`

BioRouter drives the CLI rather than `@anthropic-ai/claude-agent-sdk`, and that is a decision
rather than an omission. Anthropic's headless documentation states that it covers using the Agent
SDK via the CLI (`claude -p`) — `-p` **is** the SDK's CLI form. The SDK itself is a library for
Python and TypeScript only, and its own overview directs another language to run the CLI as a
subprocess with `-p` and `--output-format json`. BioRouter is Rust, so this is the documented
route. The SDK would also be worse here: it directs third-party developers to API-key
authentication under Anthropic's Commercial Terms, and the npm package ships nothing but the same
binary anyway.

One turn is one `claude -p` invocation. Every argument the builder produces is fixed except the
output format — the streaming path appends `--include-partial-messages` and `--verbose` afterwards
and changes nothing else — and the
prompt goes on **stdin**, never in `argv` — a flattened conversation can exceed the platform's
argv limit. The full argument list and the security reasoning for four of the flags are on
[what the child agent may not do](child-agent-isolation.md).

There are two output formats, and the ordinary chat path takes the streaming one.
`--output-format json` gives one result object per turn: BioRouter scans the emitted lines for the
`system`/`init` frame (which carries `apiKeySource`), any `system`/`api_retry` frame (which
carries an error category), and the `result` object (which carries the answer text and the
authoritative usage). `--output-format stream-json`, with `--include-partial-messages` and
`--verbose`, gives the same information as a stream of framed events — see
[a turn streams](#a-turn-streams-and-its-tool-calls-are-mirrored) below. In both cases stderr is
drained **concurrently** with stdout, so the CLI's own diagnostic survives a failure and a chatty
child cannot deadlock on a full pipe.

### Codex: `codex app-server`

`codex exec --json` is the obvious choice and it is the wrong one, for a reason that only appears
once tools are involved. `exec` has no channel for answering an approval, so the moment the agent
wants to call a tool the call fails with "user cancelled MCP tool call" — verified — and the only
ways around it are `--approve-for-me`, which forces a workspace-write sandbox, or
`--dangerously-bypass-approvals-and-sandbox`. Both hand the child more authority than BioRouter
wants it to have.

`codex app-server` speaks newline-delimited JSON-RPC 2.0 over stdio and routes every approval
back to the host as a **server-originated request** that blocks the turn until it is answered.
That is the shape BioRouter needs, because the decision stays here — ⚠ **provided the thread's
approval policy lets the request out at all.** Under `never`, codex-cli 0.148.0 and newer answer an
MCP tool-call approval inside the CLI with a refusal, so BioRouter's bridge was unreachable until
the policy changed; see
[why the policy is not `never`](child-agent-isolation.md#why-the-policy-is-not-never-qa-e-f1). The transport is therefore
genuinely bidirectional: a client that only reads responses deadlocks the first time the agent
wants to do anything. Inbound messages are classified exactly as the protocol defines them — an
`id` with no `method` is a response, a `method` with an `id` is a request that must be answered,
a `method` with no `id` is a notification.

A turn is `initialize` → `initialized` → `thread/start` → `turn/start`, then a pump that reads
notifications and answers requests until `turn/completed` or `turn/failed` arrives. Two details
are easy to get wrong and are pinned by tests:

- `turn/start` is acknowledged immediately and the turn continues as notifications, so the pump
  must run **alongside** the awaited request, not after it.
- The advisory error notification's method is the bare literal `error`, not `thread.error`. It
  breaks the dotted convention every sibling notification follows, so a match written from the
  type names alone misses it. It is recorded but is not fatal — only `turn/completed` or
  `turn/failed` ends the turn.

`initialize` identifies BioRouter honestly, as `clientInfo.name = "biorouter"`. Some harnesses
shape that field to look like the vendor's own first-party client; doing so is exactly what the
vendors' terms target, so BioRouter says who it is.

`app-server` also exposes `account/read`, `account/rateLimits/read` and `model/list`, and its
whole protocol can be regenerated with `codex app-server generate-json-schema --out DIR` rather
than reverse-engineered.

## A turn streams, and its tool calls are mirrored

Both providers implement `Provider::stream()` and report `supports_streaming() == true`
(`crates/biorouter/src/providers/claude_code.rs:764,794`,
`crates/biorouter/src/providers/codex.rs:999,1017`), so the agent takes the streaming branch. What
the user sees is what an API provider gives: markdown appearing as the model writes it, and a tool
card for every call the child makes — visible the moment it is made, resolving to success or
failure, expandable to its arguments and its result.

**Text and thinking.** Claude Code's `stream_event` frames wrap raw Anthropic Messages-API events,
so `coding_agent/claude_stream.rs` unwraps them and feeds the decoder the Anthropic provider already
uses. Codex's `item/agentMessage/delta` and `item/reasoning/*` notifications are decoded by
`coding_agent/codex_stream.rs`. Every chunk of one answer carries a stable message id, which is what
merges the chunks into a single row instead of one row per token.

**Tool calls: the mirror.** Neither child's calls can be dispatched by the agent loop, because the
child already ran them — a bridged call executed on BioRouter's side of
[the tool bridge](tool-bridge.md), behind the inspectors, permission mode, `.biorouterignore`, vault
and privacy Gate C, before the frame describing it ever reached this crate. So the provider *mirrors*
the call instead: it mints an already-resolved `ToolRequest` / `ToolResponse` message pair, of
exactly the kind every API provider produces, which the existing tool-card components render with no
frontend change.

⚠ **The mirror is also why the untrusted-output frame had to be added to the bridge.** Because the
provider mirrors rather than dispatches, a bridged result never passes through
`Agent::integrate_tool_result` — which was the guardrail's only call site, so the response half of
the mirrored pair carried *raw* tool output where every other provider's carried
`<tool-output untrusted="true" …>`. The frame is now applied in `BridgeGrant::call_for_child`, before
the result is either kept for the mirror or handed to the child, so the pair this provider mints is
byte-identical to the one an API provider would have produced. See
[Tool output is framed as untrusted on this path too](tool-bridge.md#tool-output-is-framed-as-untrusted-on-this-path-too).

Each half of the pair carries a marker — the reserved `biorouterProviderExecuted` key in the
per-tool provider metadata, valued `bridged` or `child`
(`crates/biorouter/src/providers/coding_agent/mirror.rs:63`). The agent loop honours it by
persisting and yielding the message and dispatching nothing
(`crates/biorouter/src/agents/agent.rs:7182-7202`). Without the marker the loop would dispatch the
mirrored request — a second, real execution of a call that already ran, because
`categorize_tool_requests` filters on message content and never reads metadata. The full reasoning,
the `bridged`/`child` distinction and the remaining gaps are on
[the tool bridge](tool-bridge.md#the-mirror-how-a-bridged-call-becomes-a-visible-card).

⚠ **The bridge URL is read at construction time, never from a poll.** `Agent::reply` scopes the URL
around the call that *builds* the stream, not around consuming it, so both `stream()`
implementations read the URL and spawn the child before returning the stream. The same applies to
the optional turn ceiling. A turn has none unless `BIOROUTER_CODING_AGENT_TURN_TIMEOUT_SECS` is set
to a positive number of seconds. Without it, a turn ends only when the child finishes or the user
stops it. When the key is set, the blocking path's timeout wraps an await the streaming path never
reaches, so each `stream()` applies the same limit inside itself. Every turn, blocking or streamed,
reads it from one function, `coding_agent::turn_timeout()`, and a unit test fails if either
provider brings back a fixed ceiling of its own.

## The conversation becomes one prompt

The `Provider` trait hands every call the entire conversation; both vendor CLIs take a *prompt*.
BioRouter flattens: a lone user message is passed through verbatim, and anything earlier is
wrapped in a `<conversation_history>` block with the live instruction following it, outside the
block and without a role label. Tool traffic is included as text (`[called tool: …]`,
`[tool result: …]`, capped at 4,000 characters per result) because the child otherwise looks up
what BioRouter already knows.

Replaying history as turns was measured and does not work, and `--session-id`/`--resume` works
but would move the authoritative transcript into the child. Both results, and the cost of
re-sending each turn, are on
[performance, limits and known gaps](performance-and-limits.md#why-history-is-flattened-rather-than-replayed).

## Keeping the run on the subscription

A stray credential in the daemon's environment would silently reroute the run onto a metered API
account, and the failure is quiet — which is what makes it dangerous. Claude Code's documented
auth precedence has seven levels, and `ANTHROPIC_API_KEY` outranks the subscription OAuth token;
in `-p` mode it is used with no approval prompt. Measured on a dev box: with `ANTHROPIC_API_KEY`
set to a bogus value the run reported `apiKeySource: "ANTHROPIC_API_KEY"` and still succeeded.

Two independent defences follow from that, and both are required.

1. **Remove the possibility.** Every child — including the probes — is configured through
   `configure_subscription_child`, which strips the credentials that could divert it. The list is
   grouped by what each group reroutes *to*: first-party API keys (`ANTHROPIC_API_KEY`,
   `ANTHROPIC_AUTH_TOKEN`, `OPENAI_API_KEY`, `CODEX_API_KEY`), base-URL redirection
   (`ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, `OPENAI_API_BASE`), Claude Code's alternate-backend
   switches (`CLAUDE_CODE_USE_BEDROCK`, `_VERTEX`, `_FOUNDRY`), and the AWS, Google Vertex and
   Azure credential families behind them. The same function then applies
   `prepare_agent_child_command`, which removes the **daemon's** own secrets — in particular
   `BIOROUTER_SERVER__SECRET_KEY`, without which the child would be a fully authenticated client
   of BioRouter's REST API.
2. **Assert what happened.** Each provider asks its own child, at turn time, which account the run
   would be billed to, and stops the turn if the answer is not the subscription. Reaching either
   assertion is a real defect rather than a user error, because defence 1 should have made it
   impossible — but the two failure modes are separate credentials, so both are checked.

   - **Claude Code**: `system/init`'s `apiKeySource` must be `none` or absent. Anything else stops
     the turn with an authentication error naming the likely cause, an `apiKeyHelper` in a Claude
     Code settings file, which outranks subscription sign-in.
   - **Codex**: one `account/read` round trip on the app-server connection the turn is already
     holding, taken **before** `thread/start`, so a refused turn costs no tokens at all. The
     account's `type` must be `chatgpt`; `apiKey`, `amazonBedrock` and any future type stop the
     turn. Deliberately read from the running app server rather than from `~/.codex/auth.json` —
     the file is what the server *would* load, but the process is what actually bills, and
     `CODEX_HOME`, a login after the file was read, or an install authenticating some other way
     all separate the two.

   Both fail **open on silence**: a missing `apiKeySource`, a missing `account`, an app server too
   old to know `account/read`, or one that ignores the method until a ten-second timeout expires,
   all continue the turn. A check that could not be obtained is not evidence of a metered run, and
   turning "nothing" into a refusal would take a working CLI away from the user over a suspicion.
   The metered case reports itself explicitly; it is never inferred from silence.

⚠ **`configure_subscription_child` must be called LAST**, after every `.env()`, `.envs()`,
`.arg()` and `.current_dir()` on the command. Both scrubs manipulate the same environment map
that `.env()` writes, so a later `.env()` re-admits what was removed.

The scrub is deliberately **not** "every credential-looking variable". Over-stripping has its own
regression history here — a truncated `PATH` once broke every Homebrew binary — and an
extension's declared credential is none of BioRouter's business. A unit test asserts both halves:
every listed key is removed, and `SPOKEAGENT_PASSCODE`, `PATH` and `HOME` survive untouched.

The probes run under the **same** scrubbed environment as a real turn, which is the difference
between reporting what is stored and reporting what will happen: `claude auth status` answers
"claude.ai" even when a stray `ANTHROPIC_API_KEY` is exported, so probing with the ambient
environment would describe a credential BioRouter's own runs will never use.

## Usage accounting for a turn that billed no tokens

Both providers set the `provider` field on the usage row they return. Left unset, accounting
falls back to the model name and `canonical_model_pricing` invents a per-token catalogue price
for a run that billed a subscription. `pricing::blocks_fallback_pricing` lists `claude_code` and
`codex` for the same reason, and it is why the registry ids may not be renamed.

The two vendors report token counts under different conventions, and BioRouter's four buckets
must not overlap:

- **Claude Code** reports the Anthropic shape, where `input_tokens` already excludes both cache
  buckets — exactly BioRouter's invariant, so nothing is subtracted.
- **Codex** follows OpenAI's convention, where `input_tokens` is the whole prompt count and
  `cached_input_tokens` is a cached *subset* of it. The cached part is subtracted out, otherwise
  the billed total double-counts every cached token and stops reconciling with a vendor bill.

In both cases the `total_tokens` reported for the live context gauge deliberately *includes* the
cached prefix, because that is context occupancy rather than a bill.

⚠ **And in both cases it is the LAST request's context, never the turn's sum.** One provider call
is a whole child loop, one API request per tool round trip, and both vendors' turn-level figures
add those requests up. The billed buckets above are rightly sums; the gauge is not, because context
does not accumulate across requests. Codex takes it from `tokenUsage.last`
(`coding_agent/codex_stream.rs`). Claude Code read the `result` sum until 2026-10-18, so a Haiku 4.5
turn with four tool calls showed **175,391 of a 200,000 window** against a real 59,374 and the
next showed 294,875, while auto-compaction concluded that "the system prompt and tools alone are over
the compaction threshold" and gave up. It now takes each main-session request's own usage from the
stream (`message_start`, overlaid by `message_delta`), falling back to `result.usage.iterations`
(which names only the final request) and then to the sum only when `num_turns` is 1; see
`claude_stream::terminal_usage`. The per-reply token budget counts what a call billed, so it still
sees the whole loop (`agents/budget.rs`).

## Errors are typed, not collapsed

Setup failures and turn failures are mapped onto typed provider errors so the retry layer can
tell a credential problem it must not retry from a blip it should: `authentication_failed`,
`oauth_org_not_allowed` and `billing_error` become authentication errors, `rate_limit` becomes a
rate-limit error, `overloaded`/`server_error` become server errors, `max_output_tokens` becomes a
context-length error. A missing CLI stays an execution error, because no retry and no credential
change fixes it. Every setup error names the exact command the user should run — that is the whole
reason the setup errors are built separately from the generic mapper. The four states and their
messages are on [installing and signing in](installing-and-signing-in.md).

## Thinking effort climbs the CLI's own ladder

Both CLIs expose a taller reasoning scale than the API providers do —
`low, medium, high, xhigh, max` — so these two providers do not reuse the shared
`ReasoningEffort::provider_effort()` helper, which stops at `high` because `high` is the top of the
*API* scale. They climb their own ladder instead:

| BioRouter `/effort` | Claude Code | Codex, a model in the live, stored or built-in list | Codex, a model in none |
| --- | --- | --- | --- |
| `quick` | `low` | the lowest ordinary rung the model's row lists | nothing sent |
| *default* | `high` | the row's own `defaultReasoningEffort` | nothing sent |
| `deep` | `max` | the highest ordinary rung the row lists, never `ultra` | nothing sent |

Claude Code's column holds for every model both measured CLIs list, since each row lists `low`
through `max`. A row the CLI lists with fewer levels moves the request to the highest level it
lists at or below the one asked for, else its lowest, and a row that says `supportsEffort: false`
gets no `--effort` at all, because the CLI accepts a level it does not offer with only a warning and
falls back silently. A model in no list gets the column as shown.

Three things follow that are worth knowing before you rely on it.

**Codex's default is the model's own.** The default effort asks Codex for exactly what the model
would do unprompted by using the `defaultReasoningEffort` its `model/list` row carries. In
`codex-cli` 0.177.4 it is `low` on GPT-6.2 and GPT-6.1, and `medium` on GPT-6.3 Astra and the
other listed models. An old turn template specified `high`, and the runtime row always
overrode it.

**Claude Code's default is not silent.** Everywhere else in BioRouter the default effort means "say
nothing and let the model choose". For Claude Code it emits `high`, so every turn, including from
someone who has never typed `/effort`, asks for more reasoning than the CLI's default. That is
deliberate: a coding agent is what you reach for when the work is hard. It also costs thinking
tokens against your own subscription on every turn, which is the trade being made.

**Codex's ladder is per-model, so `deep` lands differently.** Every model on the built-in list
lists `max` and gets it (`model/list` on `codex-cli` 0.177.4, 2026-12-13). A model in no list gets
nothing: Codex applies its own default. Sending an unadvertised rung is *accepted* rather than
rejected (measured on `gpt-5.5`, which had no `max`), so the failure mode is a silent clamp or a
silent ignore, and there is no way to tell which from the outside. A guess could only ever deliver
less than asked, so BioRouter sends only what the model's row lists.

The hidden review model `codex-auto-review` is in no list Biorouter reads, so it gets nothing.

**`deep` uses the strongest ordinary effort.** Seven bundled Codex models list `ultra` above
`max`, including GPT-6.3 Astra, both GPT-6.2 models, both GPT-6.1 models, `gpt-6-astra` and
`gpt-6-sol`. In the 0.177.4 capture GPT-6.3 Astra also lists `persistent`. For these models,
`/effort deep` selects `max`.

## Using one for a single task, without rebinding the chat

A coding agent does not have to become the whole conversation's provider. A chat bound to any
other model can hand one task to `claude_code` or `codex` by spawning a subagent and naming the
provider in the spawn's settings:

```json
{
  "instructions": "Refactor the cohort-loading module and run its tests.",
  "settings": { "provider": "claude_code" }
}
```

This works through machinery that already existed rather than through anything added for these
providers. `TaskConfig` carries an `Arc<dyn Provider>`, and `subagent_tool::apply_settings_overrides`
resolves the named provider and applies the privacy rules to the pair before the child's session row
is written.

The child gets what a child on any other model gets: its chat's capabilities and extensions,
narrowed or added to by the spawn, with a private extension left out of a public child (the parent
is told which ones) and Workspace Control, Crew, Models and Settings never given to a subagent. It
calls them over its own bridge, its runtime profile keeps every tool of what it loaded so a steer
or a follow-up in its tab finds them again, and its prompt lists the tools its bridge serves. A
Claude Code or Codex chat's own spawn starts its child the same way, from the chat's roster. See
[the tool bridge](tool-bridge.md#a-subagent-holds-what-a-subagent-on-any-other-model-holds) for the
details and the two differences that remain.

There is deliberately **no** separate `delegate_to_claude_agent` tool, and the reason is recorded in
the agent's own code: `Agent::subagent_tool_enabled` exists because when two delegation mechanisms
are armed at once the model reaches for the more general one, and the declared alternative becomes
dead configuration. A second tool covering the same ground would reproduce that, so delegation stays
one mechanism with a provider argument.

The privacy consequence follows automatically and is worth stating, because it is the case a reader
will want to check. Both providers are `Public`, so a **private** parent naming either one as its
child's provider is refused outright — not flagged for approval, refused. A subagent spawn arrives
as tool arguments the model wrote, so a private parent handing private-origin prompt text to a
public model it chose itself is an agent-initiated disclosure with no human in the loop to escalate
to, and `apply_settings_overrides` runs in-process inside the parent's turn where there is nothing to
escalate to. The refusal is the same one that governs every other public model, which is why it
needed no new rule here — and why there is no second list of provider names that a future provider
could be forgotten from.

## Related documentation

- [Installing and signing in](installing-and-signing-in.md) — the setup path, the four card
  states, and the `GET /coding_agents/status` route behind them.
- [The tool bridge](tool-bridge.md) — how BioRouter's own tools reach the child once the child's
  own tools are off.
- [What the child agent may not do](child-agent-isolation.md) — the isolation flags and the
  measurements behind them.
- [Compliance: vendor terms, BAA and PHI](compliance.md) — why the credential handling above is
  the compliance boundary, and why both providers are `Public`.
- [Performance, limits and known gaps](performance-and-limits.md) — latency, prompt overhead, and
  what the streaming path does and does not cover.
- [Streaming and tool-call parity](streaming-and-tool-call-parity.md) — the design record behind the
  streaming path and the mirror, and what was deliberately deferred.
- [Model provider integration references](../README.md) — the parent folder and the API-key
  provider references.
- [Subagents](../../agent-loop/subagents.md) — the delegation mechanism the section above
  uses, and the settings a spawn accepts.
- [Environment variables](../../configuration/environment-variables.md) — where the two command
  keys sit among all other configuration.
