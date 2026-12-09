# Models tab and chat-driven model setup

> **What this is.** A design for a Models page in the sidebar and for model tools in the chat, so
> a person can set up, install, sign in to and check every kind of model Biorouter uses (chat
> providers, coding agents, local runtimes, decision models, speech models), from the page or by
> asking the agent. It also adds two local decision models, Clef 27B and Clef-Flash 9B, on the
> bundled Llama Server, with image input. Secrets go only into a password box. A person confirms
> every change in a card, and every card that leads to a saved key being sent says where it goes.
> After each setup, Biorouter runs a real check.
> **Status:** Current: built (design revision 4, 2026-12-05: the third review's findings fixed; see
> "Changes in revision 4". Revision 3 applied the orchestrator's decisions, reversed decision 10
> and added local Clef). All six pull requests are built. For PR 1 (the check service, its routes
> and the CLI), PR 2 (the Models page) and PR 4 (the chat tools), what each does differently from
> this text is in "What PR 1 built", "What PR 2 built" and "What PR 4 built" near the end, and the
> page itself is described in [The Models page](../desktop-ui/models-page.md). PR 3's extractions
> are recorded in [privacy tiers](../security/privacy-tiers.md). PR 5, installs and sign-in (pull
> request 652), and PR 6, local Clef decision models (pull request 655, with the chat install in
> 669), are described in their sections here; the user guide for the chat tools is
> [Model setup](../extensions/built-in/models.md).
> Line numbers below were read at d178166e0 and drift as the code moves.
> **Audience:** The maintainer who will approve the plan, and the agents who will build it in the
> six pull requests listed at the end.

## Summary

The owner's request has four parts:

- a **Models** entry in the sidebar's Components list, which Settings' provider links point to;
- the same setup reachable from a chat, so the agent can orchestrate it in any direction (coding
  agents to UCSF Versa, Azure or Bedrock and back, public APIs, Ollama, decision models, speech
  models);
- a real check that each model answers once it is set up, run in parallel where it can be;
- local decision models Clef 27B and Clef-Flash 9B on the bundled Llama Server, with image input,
  behind the Decision Model API and shown on the Models page.

This design does the first three by reusing what Crew already proved:

- a default-on capability (`models`) with two person tools, `models__read` and `models__change`,
  each taking `{action, params}`;
- a daemon-side host that calls the same service functions the HTTP routes call;
- an existing proof-backed card for every change.

Secrets travel only through the existing secret card (#117), gaining one new destination: a
provider. The model learns which key names were saved and whether the check passed. It never
learns a value.

Checks run in one daemon job:

- bounded concurrency;
- registered as active work, so the chat's Stop and the page's Stop both end it;
- results shown on the Models page and in the tool row of the chat.

Installing Claude Code, Codex or Ollama reuses the desktop's existing dependency installer. It
runs only after a click in a card that shows the command the app itself will run. Updating an
installed coding-agent CLI is the Codex live-models pull request's action, which this design calls
rather than copies. Signing in to a vendor stays the person's own act in a terminal.

Nothing here lets an agent move a chat's tier:

- switching a chat's model goes through Gate A's own body, and the card shows DR-26's
  cross-institution warning before the person confirms;
- a chat's decision models stay a person's confirmed save (DR-33);
- on a keyless `biorouter serve` daemon the change tools are not offered at all.

Nothing here sends a saved key without a person seeing where it goes:

- no read action in the chat sends a request to any provider;
- every action that sends a saved key (a check, a switch, a new default) goes through a card, or
  a click on the Models page, that shows the provider, its tier and institution, and the address
  the key goes to, with a plain warning line when that address is not the provider's default. A
  provider that declares no default (Azure OpenAI's endpoint, a custom provider's base URL) shows
  its address with no warning line; the person reads the host;
- the agent never sends a key without that card, and building a card sends nothing: a card's
  preview reads configuration and provider metadata only, and constructs no provider;
- a row's own **Check** on the page asks again, inline, when its line carries a warning, and
  **Check all** always opens a short list first, where the person can leave targets out;
- a chat on a public model, and an HTTP caller without private standing, sees private providers'
  names and states, never their addresses, deployments or profile names. A caller that cannot see
  a private provider's address cannot start a check of it either. This is consistency, not a
  barrier: `GET /config` already returns every non-secret setting to any holder of the daemon
  secret, and the owner's 2026-09-29 ruling leaves that alone.

The local Clef models run in a second Llama Server process kept apart from the chat model's, so a
decision never waits on a chat reply and a chat model switch never stops the decision server.
Their files are pinned by repository revision, size and SHA-256, and a newly downloaded file whose
hash does not match is refused. The same check is added for the two chat models; a chat model file
that is already on the computer is checked once in the background, and a mismatch there is a
warning with **Download again**, not a refusal of a model that works today.

## Changes in revision 4

The third review's findings, each answered under "Review notes", third review. In short:

- **`set_default` from a chat never touches SD-12's launch pin or SD-10's served standing.** The
  host runs the extracted write body, which adopts nothing; `ProvenChoice` is dropped. The pin is
  read only on a keyless daemon, where the change tools do not exist, and a census pins the two
  adoption functions to the provider routes.
- **The `switch_chat` card's DR-26 preview constructs no provider and samples no capability.** It
  uses the same pure host predicates every provider's `tier()` and `affiliation()` use, applied to
  the address `describe` resolves. A census line lists every provider construction in the models
  code, and a recording-server test covers `switch_chat` itself.
- **A card's confirm compares the drawn card's own snapshot** of every destination key, including
  `AWS_PROFILE`, `AWS_REGION`, a custom provider's `base_url` and `api_key_env`.
- **A row's Check asks again inline when its line warns**, and **Check all always opens its list**,
  with a checkbox per target, a cost line, and local models in use by a chat (or not loaded) left
  out.
- **SD-22 is narrowed:** the served person may check a private target only with private standing,
  the decision `HttpCaller` already makes for listings (SD-10). The page-started job's results for
  private targets are reduced, and only a person may stop it.
- **`GET /models/status` and `GET /models/checks/{id}` reduce private rows** for a caller without
  private standing, and the design says plainly that `GET /config` already returns the same
  settings to any holder of the secret.
- **The `Provider` card destination is minted only by the models host**, bound to its chat and
  provider; the writer applies the same destination rule the HTTP routes apply, and never offers a
  program or certificate path as a field.
- **`BindStanding::from_approved_card` takes a `ProvenApproval`**, a value only the pending-action
  registry mints, for a proof-backed card a proven surface allowed. An ordering test keeps
  `raise_baseline` and the raise refusal ahead of the bind.
- **Stale results are dropped by construction:** `Config`'s two write choke points tell
  `model_setup` which keys changed, and each target's result is its own file, written by rename.
- **Decision images:** `POST /decisions/decide` applies the gates it applies today, images
  included, and takes data URLs only; the decision provider id is listed in every place that
  matches it, and `is_unmetered_decision_provider` is pinned as a pricing input only.
- **Hash checks** refuse a new download that does not match, but warn on a chat model already on
  the computer; an Ollama layer is checked against its own content address, not the Hugging Face
  pin.
- **The pull request plan:** PR 3 now follows PR 1 (both edit `routes/config_management.rs`); the
  shared-file table gains `config_management.rs`, `routes/agent.rs`,
  `extension_manager_extension.rs` (which `platform/follow-ups` and PR A change),
  `docs/crew/command-line.md` (which `fix/crew-multifile-send` and PR 2's copy sweep change) and
  `platform/claude-code-live-models` by name; PR 6's base and dependencies agree.
- **The copy sweep's gate list** gains the website pages, the assembled `landing/docs.html`, the
  Crew manual checker, and exemptions for history records and shipped release notes.

## Changes in revision 3

- **Decision 10 is reversed.** Two owner rulings decide it: an agent on the person's own computer
  forging approval or editing local files is not a threat to design against, and designs stay
  simple (2026-09-29); a person who insists may proceed past a warning, while an agent never does
  an iffy thing automatically (2026-08-02). Removed:
  - the Usual, Confirmed and Unconfirmed address standings;
  - `destination-record.json` and the in-memory launch half beside SD-12's pin;
  - the keyed HMAC configuration fingerprint;
  - retyping an address in a card, the "Address not confirmed" status and **Confirm address…**;
  - Check all leaving a target out, and the tests and live steps that covered all of these.
- **Kept and made the one rule:** no read action sends a request, and every action that sends a
  saved key shows the provider, tier, institution and destination address first, with a plain
  warning line when the address is not the provider's default ("Where a key goes").
- **One small rule added so a card stays truthful:** a card's confirm re-reads the address and
  sends nothing if it changed after the card was drawn.
- **"Not checked" without a fingerprint.** A stored result is dropped when Biorouter itself writes
  that target's configuration. A change made outside Biorouter is not noticed; the row keeps its
  age and **Check again** shows the truth.
- **Decisions 1 to 9 and 11 are taken as their defaults.** Custom provider create and delete, and
  raw Hugging Face specs on `/llamacpp/ensure`, stay out of scope and are listed under
  "Follow-ups", not filed.
- **SD-20 becomes SD-22.** SD-20 is taken on `main` (`docs/deployment/serve-decisions.md:1769`,
  the served person's dictation history), and the skill auto-update design claims SD-21.
- **PR 6 added: local Clef on Llama Server**, from the local-decision-models research and the
  owner's 2026-12-05 decisions (no Laya; image input now). It depends on the llama.cpp b12977
  pull request and on PR 1.
- **PR 5 now builds on the Codex live-models PR A** (`platform/codex-live-models`); "PR 5 and the
  coding-agent update action" says exactly how.
- **Coordination with work in flight:** a shared-file table names, for each file, which branch
  lands first.
- **New finding:** Clef-Flash publishes a projector (`mmproj-Clef-Flash-Q8_0.gguf`), so both Clef
  models ship with image input.
- **New finding:** at b12977, `-hf` takes no revision. `-mu` and `-mmu` take a URL, which can name
  a commit. Either way the SHA-256 check after download is the gate.
- **Re-verified at `origin/main` d178166e0.** Every line number moved; corrections are listed
  under "Drift found while verifying". The ones that change the build: `PLATFORM_EXTENSIONS` holds
  ten entries, so `models` makes eleven; the delegation exclusion list already matches CLAUDE.md;
  `Agent::update_provider` revokes the Biorouter Browser's grant as well as Copilot's.
- **Live scenarios are renumbered L1 to L21**, and the closing pull request table says which
  pull request covers each.

## What the code has today

### How this was verified

Each fact below was read in the code at `origin/main` d178166e0, in a worktree at that commit.
CodeGraph's index on this machine covers the main checkout at eb04c3044, an older ancestor, and
the worktree has no index (building one is the owner's decision). CodeGraph was used to find
areas; every line number was read with `git grep` at d178166e0.

### Crew person tools are the pattern to copy

- `crates/biorouter/src/crew/tool_host.rs` defines:
  - `READ_ACTIONS` (line 45) and `CHANGE_ACTIONS` (line 83);
  - `PersonToolCall` (line 200), which carries the call's admitted `CallCapability`, cancel token
    and `PendingUserActions`;
  - the `CrewToolHost` trait (261), with a process-global `install` (291) and `get` (297).
- The daemon installs its host from `crates/biorouter-server/src/routes/crew_tools/mod.rs` (line
  133), called at `crates/biorouter-server/src/commands/agent.rs:659`. An order test reads that
  call at line 889.
- Each change parks a `ToolApproval` with `requires_user_proof: true`.
- Crew's step cards (`CrewStep`) hold no input. They can only be dismissed, and the parked call
  re-reads the daemon. `dismiss_crew_step` (`routes/action_required.rs:636`) asks `session_reach`.
- `ui/desktop/src/components/crew/chat/CrewStepCard.tsx` draws its buttons only while the daemon
  waits on the card (WI-17, comment at line 24): received on the chat's live stream, not ended,
  turn still running. Read back from a transcript, it draws one fixed line. The daemon never
  stores a step card that waits.
- Crew is a capability, not an extension. Every `PLATFORM_EXTENSIONS` entry is a capability
  (`ExtensionConfig::is_capability`, `agents/extension.rs:514`), `crew_is_a_capability` (1034)
  pins Crew's, and Extension Manager refuses to toggle one (`capability_management_refusal`,
  `agents/extension_manager.rs:66`).
- `PLATFORM_EXTENSIONS` (`agents/extension.rs:47`) holds ten entries: todo, chatrecall, workspace,
  extensionmanager, skills, code_execution, decisions, dictionary, crew and browser.
  `workspace_is_a_default_on_capability_granting_its_whole_surface` (1003) and
  `platform_extension_defaults_match_capabilities` (1011, count at 1014) assert it. Adding
  `models` makes eleven.

### Crew scope, decision chats and an extension's privacy class

- Gate B-1 is an allowlist. `crew::scoped_tool_allowed` (`crew/mod.rs:683`) admits only
  `SCOPED_CREW_TOOLS` and `todo__*` in a Crew-scoped chat. `CrewManager::authorize_session_tool`
  (`crew/mod.rs:4482`) applies it at `agents/agent.rs` lines 8880, 11512 and 12877, at listing and
  at dispatch. Any new tool is withheld from a scoped chat with no edit to that list.
- A decision chat (`providers/decision/chat.rs`) takes no tools: `Agent::reply` answers it itself.
- `privacy::resolve_extension` (`privacy/extensions.rs:159`) returns Public for any key the private
  registry does not list. A platform extension that is not listed is therefore offered by Gates C,
  E and F in public and private chats alike.

### The secret card already exists

- `ActionRequiredData::SecretRequest` (`crates/biorouter/src/conversation/message.rs:162`)
  carries `keys: Vec<SecretKeyRequest>` (260) and a `SecretDestination` (276). The destination is
  `Keyring` or `ExtensionEnv { extension_name }` (282).
- `crates/biorouter/src/extension_install/credentials.rs` provides `park_credentials` (200),
  `request_credentials` (222), `submit_credentials` (243) and `cancel_credentials` (340), with a
  15-minute `DEFAULT_CREDENTIAL_TTL` (69).
- `submit_credentials` drops keys that were not asked for, writes through `Config::set_secret`,
  rolls back on failure and resolves with key names only.
- The destination rides in the caller's `CredentialSpec`. `park_credentials`' one production
  caller is the extension install transaction (`extension_install/transaction.rs:1288`, through
  `request_credentials`); the rest are tests.
- `POST /action-required/secrets` (`submit_secrets`, `routes/action_required.rs:362`) refuses
  without `user_action_proof == Proven`, using `UNPROVEN_REFUSAL` (434) or `NO_KEY_REFUSAL` (440).
- `resolve_trusted_sessionless_secret` (`crates/biorouter/src/pending_user_action.rs:844`) is
  `pub(crate)`, so a new destination writer has to live in the core crate.
- `ui/desktop/src/components/SecretRequestCard.tsx` renders the card. It has no
  `isBrowserSurface()` branch.
- The CLI answers the card in `collect_secrets`
  (`crates/biorouter-cli/src/commands/shared_conversation.rs:947`), with echo off. The in-process
  CLI session prints a `SecretRequest` (`session/output.rs:322`) but cannot answer it, and
  `session watch` shows one (`commands/session_watch/cards.rs`).

### Proofs and provider routes

- `auth::user_action_proof` (`crates/biorouter-server/src/auth.rs:247`) returns `Proven`,
  `Unproven` or `NoKeyInstalled`. `served_person_present` (378) and `provider_choice_proof` (422)
  add SD-18's served person: a `NoKeyInstalled` daemon whose launcher promised no key, with the
  served document's cookie and same-origin Fetch Metadata.
- `user_proof_available()` (`pending_user_action.rs:579`, setter at 573) is set at daemon start
  (`commands/agent.rs:636`). It is false on `serve` and on ACP
  (`crates/biorouter-acp/src/server.rs:398`).
- `crates/biorouter-server/src/routes/config_management.rs`:
  - `upsert_config` asks `config_write_refusal` (`crates/biorouter/src/settings/write_gate.rs`,
    moved there from this file by agent settings S2), which checks, in order: the master switch,
    usage limits, the capability key under the request's provider-choice proof, then
    `destination_change_refusal`. After writing it calls `adopt_person_provider_choice`.
  - `set_config_provider` (2957) does one write of provider and model, then adoption.
  - `check_provider` (2570) refuses an unproven live or candidate check with 403 (line 2607). It
    builds the provider under overrides and reports an authentication failure as 422 through
    `live_credential_refusal` (2923). That sentence copies the provider's own message
    (`"{display_name} rejected these credentials: …"`, line 2937). Every other error, a network
    failure included, passes as no refusal.
  - `detect_provider` (2061) needs only the daemon secret.
  - `GET /config/provider_setup` (`get_provider_setup_access`) is at 3118.
  - The routes are registered at 3222-3265.
  - `GET /config` (`read_all_config`, 1506) and `POST /config/read` (1276) return every
    non-secret setting, endpoints, deployments, `AWS_PROFILE` and `AWS_REGION` included, to a
    caller holding only the daemon secret.
  - `adopt_person_provider_choice` (3010) is called by three routes: `upsert_config` (499),
    `remove_config` (1102) and `set_config_provider` (2997). It moves SD-12's launch pin
    (`launch::adopt_person_choice`) and SD-10's served standing
    (`auth::adopt_served_operator_capability`), and only after `is_provider_choice_proven`.
- The launch pin is read only for a request whose proof is `NoKeyInstalled`:
  `new_chat_bind_decision` (`routes/agent.rs:553`) and `RestoreStanding::of` (about 634) ask
  `capability_config_moved_since_launch` in that arm alone. A daemon that holds a user-action key
  answers `Proven` or `Unproven` for its whole life, so it never reads the pin. The served
  operator (`auth.rs:291-345`) exists only on a `serve` daemon with a browser token.
- `HttpCaller` (`routes/session_reach.rs:993`) is resolved once per request. Its `capability()` is
  Private when the request states a private provider (`X-Caller-Provider`) or comes from a `serve`
  page whose operator tier is private (SD-10), and `admits` asks `refuse_unless_reachable` with
  that and the proof. A test reads every method of `impl HttpCaller` and allows only the dictation
  history's methods to read the served person (SD-20).
- Custom provider create (about line 2340), update (2449) and delete (2394) ask only the daemon
  secret.
- The desktop's provider modal already checks before it saves
  (`settings/providers/modal/subcomponents/handlers/DefaultSubmitHandler.tsx`): a candidate check
  with the typed values (`checkCandidateCredentials`, defined at line 25, called at 145), then the
  upserts, then a plain `checkProvider` (167). It runs no Reply or Tool call step and stores no
  result.

### Where a provider's key is sent

- `providers/destination_keys.rs` lists `DESTINATION_CONFIG_KEYS` (line 27: `OPENAI_HOST`,
  `AZURE_OPENAI_ENDPOINT`, `VERSA_AZURE_ENDPOINT`, `AWS_PROFILE`, `AWS_REGION` and others) and
  `is_destination_key` (310). The list also holds program and certificate paths that are not
  addresses: `CLAUDE_CODE_COMMAND`, `CODEX_COMMAND`, `BIOROUTER_CA_CERT_PATH`,
  `BIOROUTER_CLIENT_CERT_PATH`, `BIOROUTER_CLIENT_KEY_PATH` and `LLAMACPP_EXTRA_ARGS`.
- `destination_change_refusal` (`settings/write_gate.rs`, in `config_management.rs` until agent
  settings S2) asks the proof before `/config/upsert` or `/config/remove` moves one, unless
  `leaves_destination_unchanged` says the write moves nothing; `declared_defaults` (667) reads
  every default a provider declares for a key. Both guard HTTP only: `config.yaml` is still
  writable by the agent's shell (DR-14 deferred), and every sender follows the file.
- Every write of a setting goes through `Config::save_values` (`config/base.rs:1772`) and every
  write of a secret through `write_secret_values` (2648).
- Every provider's `tier()` and `affiliation()` come from pure host predicates over its resolved
  address: `ucsf_gateway_tier` and `ucsf_gateway_affiliation` (`providers/mod.rs:291, 320`) for
  the Versa providers, `self_hosted_tier` and `self_hosted_affiliation` (301, 359) for Ollama,
  Llama Server and custom engines, or a fixed tier. Ollama also reads the model name
  (`is_ollama_cloud_model`) and facts an earlier `/api/show` cached (`MODEL_FACTS`); reading the
  cache sends nothing. The decision models already follow this pattern: `declared_axes`
  (`providers/decision/chat.rs:134`) is "the pure function the decision adapter's own tier comes
  from", and DR-33's fold reads it with no network.
- `GET /config/providers` builds every configured provider to read its tier and affiliation
  (`resolve_provider_axes`, `config_management.rs:1642`). Building one sends nothing in the
  providers checked; it is still a construction, which this design keeps out of every card.
- `GET /config/providers/{name}/models` (`get_provider_models`, 1806) asks no proof. For a
  provider with a live listing it builds the provider and sends its saved key to the host the
  settings name. Its comment (1816-1819) says this adds no reach, because every chat on that
  provider already sends the key there.
- A custom provider's JSON names its `base_url` and, in `api_key_env`
  (`config/declarative_providers.rs:49`), which saved secret it sends. A hand-written file can name
  another provider's key.
- `biorouter_server::launch` keeps SD-12's launch pin (`LaunchState`, `launch.rs:77`), updated only
  by `adopt_person_choice` (216) after a proven provider route wrote the key. This design does not
  touch it.

### Gate A, the running turn and the agent routes

- `update_agent_provider` is at `crates/biorouter-server/src/routes/agent.rs:2324`, behind
  `authorize_agent_control` (218). Four census anchors read its body and must survive PR 3's
  extraction:
  - the tests in `routes/agent.rs` at lines 5576, 7384, 7394 and 7453;
  - `auth.rs:1353`, which expects `is_user_action(` inside `update_agent_provider`;
  - `crates/biorouter-server/tests/privacy_ar15_is_retired.rs:356`, whose scan starts at
    `update_agent_provider` and expects `TierRaiseNeedsUser` and `raise_baseline`;
  - `crates/biorouter/tests/privacy_guard_wiring.rs:2571`.
- The route returns DR-26's cross-institution notice (`Agent::cross_affiliation_notice`,
  `agents/agent.rs:19262`) as its 200 body.
- `Agent::update_provider` (`agent.rs:18980`):
  - refuses a Crew chat (`ensure_session_crew_compatible`, 10188, and Crew's
    `check_provider_binding`);
  - revokes both the Biorouter Copilot grant (`computer_use`) and the Biorouter Browser grant
    (`browser_use`);
  - runs Gate A's conditional write, then installs the slot through `install_bound_provider`
    (10351), which wraps decision models (DR-33);
  - takes no turn lock.
- A running turn does not follow a mid-turn switch for its model requests:
  - `reply_internal` pins `reply_provider` once (`agent.rs:15975`), and every iteration uses
    `Arc::clone(&reply_provider)` (16678);
  - tool calls are sampled within the turn's ceiling (`call_capability` at 8852), and the comment
    at 11853 says a switch "applies at the next turn";
  - a spawn waits for the next turn (`TurnCall`, 5376);
  - mid-turn compaction (`run_mid_turn_compaction`, 15878, called at 16647) is the one step that
    reads the slot again.
- `ExtensionManager::cross_affiliation_warnings` (`extension_manager.rs:3661`) takes an admitted
  `CallCapability`. A `CallCapability` has two production constructors, `sample(&SharedProvider)`
  (`privacy/capability.rs:68`), which needs a built provider in a slot, and `public_enforced()`.
  Their census is in `crates/biorouter/tests/privacy_capability.rs`, not in
  `privacy_guard_wiring.rs`. The sentence itself comes from the pure
  `privacy::affiliation::cross_affiliation_warning` (`privacy/affiliation.rs:836`), which takes a
  model affiliation and an extension's.
- Gate H's census rows in `privacy_guard_wiring.rs` count `assert_alt_provider_matches_session`
  and `assert_alt_tier_allowed`, not provider constructions. The second has one site,
  `DecisionService::privacy_allows` (`decision/service.rs:2572`), which every decision passes
  through, `POST /decisions/decide` included.
- A parked approval's waiter receives only a `UserActionOutcome` (`pending_user_action.rs:253`).
  Who answered is a `DecisionAuthority` (379), a newtype with private constructors, checked inside
  `resolve_matching`: an allow on a `requires_user_proof` request lands only from a proven person
  (`is_proven_person`: the user-action proof, or a terminal or TUI prompt this process owns).
- No chat tool switches a chat's model today. Only the model picker calls `/agent/update_provider`.
- `/agent/call_tool` refuses Crew's person tools in every chat (`direct_person_tool_refusal`, line
  4089) inside `call_tool_boundary_refusal` (3849), because their cards need a turn.

### Capabilities, the bridge and the delegation gate

- `CODING_AGENT_BRIDGE_POLICIES` is at `agents/agent.rs:1383`, with the per-extension allowlists
  above it (1127-1376; skills at 1340, extension manager at 1350, Crew at 1376). Crew's read,
  change, connections and request tools are bridged.
- `every_bundled_capability_is_bridged_or_withheld_on_purpose` (`agent.rs:23642`) makes a new
  capability pick one or the other.
- Through the bridge a parked call waits at most the bridge's remaining deadline (570 s,
  `coding_agent/bridge.rs:2484`).
- `is_not_counted_by_the_delegation_gate` (`extension_manager.rs:3125`) excludes the spawn
  extension, `decisions`, `dictionary` and `browser`, as CLAUDE.md says. `crew` is counted.

### Active work, progress and live updates

- `ActiveWorkKind` (`crates/biorouter-mcp/src/active_work.rs:24`) has `BackgroundJob`,
  `BackgroundTool`, `Subagent`, `ForegroundCommand`, `DetachedTurn` and `JobWatch`, with id
  prefixes `bg`, `tooljob`, `sub`, `fg`, `dturn` and `watch`. There is no kind for a model check,
  and the prefix `check` is free.
- A row with no `session_id` is answered as a private chat's: `HttpCaller::lists_work`
  (`routes/session_reach.rs:1100`) lists it only to an admitted caller, and `work_reach` (804)
  refuses its cancel to anyone else.
- `ActiveWorkItemDto.kind` is a plain `string` in the generated client (`types.gen.ts:178`).
  Nothing in the renderer calls `listActiveWork` or `cancelActiveWork`; only
  `activeWorkUserProof.test.ts` names them, for the panel that is still deferred.
- Live updates:
  - The tool row renders MCP `notifications/progress` (`ToolProgress`,
    `ToolCallWithResponse.tsx:2884`).
  - Platform extensions return a dead `subscribe` channel today (for example
    `extension_manager_extension.rs:3813`), so a capability that wants progress has to implement
    `subscribe`.
  - `/catalog/changes` is a long poll carrying `CatalogChanged` (`crates/biorouter/src/catalog.rs:122`).
    The renderer reads it through `utils/catalogSubscription.ts`.

### Installers and coding agents

- The shared dependency spec is `crates/biorouter/src/system.rs` (specs at 35-88: git, uv, python,
  node, aws, llama-server and rust), with `install_command` (476), `check_all` (554) and
  `status_of` (598). It has no entry for `claude`, `codex` or `ollama`.
- The desktop reads the spec through `biorouter doctor --format json`, with a fallback copy in
  `ui/desktop/src/utils/dependencyChecker.ts`.
- IPC `dep:check` (`dependencyChecker.ts:770`) returns each dependency with the `installCmd` main
  will run. IPC `dep:install` (779) takes a dependency name, looks the command up in that same list
  and runs it (preload at `preload.ts:1412-1413`). `DependencySetupModal` already runs `curl … |
  sh` for uv after one click.
- `crates/biorouter/src/providers/coding_agent/discovery.rs` (`install_hint`, 127) gives:
  - Claude Code: `curl -fsSL https://claude.ai/install.sh | bash` (133), or `npm install -g
    @anthropic-ai/claude-code` on Windows;
  - Codex: `npm install -g @openai/codex@latest` (136);
  - sign-in: `claude auth login` and `codex login` (151-152).
- `codingAgentControls.tsx:433-436` says there is deliberately no "Install for me" button, because
  installing another vendor's toolchain is the person's decision. Decision 1 reverses that, and
  PR 5 rewrites the comment.
- Ollama's only install path today is a link to `https://ollama.com/download`
  (`OLLAMA_DOWNLOAD_URL`, `providers/decision/install.rs:105`; `ollamaDetection.ts:10`).
- Pulling Ollama models:
  - `POST /decisions/models/install` takes only a model Biorouter offers: `preflight` (289) asks
    `installable` (109) first, then refuses an Ollama that is not on this computer. The route asks
    only the daemon secret.
  - `INSTALLABLE_DECISION_MODELS` (74) lists `tev1:0.8b` and `clef-flash:latest` (82).
  - `decision::install::pull` (358) is generic over a name but checks for the `decision`
    capability afterwards.
  - Chat models are pulled from the renderer (`pullOllamaModel`, `ollamaDetection.ts:289`), by
    `OllamaInlineCard` (240) and `LocalModelInventory` (292), always with a catalog or recommended
    tag. No daemon route pulls a chat model. (PR 5 added `POST /ollama/pull`, and
    `pullOllamaModel` now calls it.)
- `POST /llamacpp/ensure` asks only the daemon secret and accepts a raw `owner/repo:QUANT` spec as
  well as catalog names (`resolve_chat_model_source`, `providers/llamacpp.rs:535`).

### Verification primitives

- `providers/provider_test.rs` (`test_provider_configuration`): the provider test with the prompt
  "What is the weather like in San Francisco today?" (line 20) and a sample `get_weather` tool
  (41). It does not assert that a tool call came back.
- `providers/readiness.rs`.
- Llama Server warm-up (`routes/llamacpp.rs:351`; the routes are at 441-445).
- `/decisions/decide` (`routes/decisions.rs`, routes at 2470-2500).
- The dictation self-test worker role and `/dictation/bench` (`routes/dictation.rs:3564`).
- `providers/auto_detect.rs:290` (`detect_provider_from_api_key`) sends a pasted key to every
  candidate vendor until one accepts it.

### Provider keys the cards will show

- `versa_azure`: `VERSA_AZURE_API_KEY`, secret (`versa_azure.rs:874`).
- `versa_bedrock`: `VERSA_BEDROCK_ACCESS_KEY_ID` and `VERSA_BEDROCK_SECRET_ACCESS_KEY`, both secret
  (`versa_bedrock.rs:592-593`).
- `azure_openai`: `AZURE_OPENAI_ENDPOINT` and `AZURE_OPENAI_DEPLOYMENT_NAME` (settings), and
  `AZURE_OPENAI_API_KEY` (secret, optional, because Azure sign-in also works) (`azure.rs:362-370`).
- `aws_bedrock`: `AWS_PROFILE` (default `default`) and `AWS_REGION` (default `us-west-2`)
  (`bedrock.rs:373-374`). The credentials stay in the AWS profile, which the secret guard keeps
  away from the model.
- `baseten`: `BASETEN_API_KEY`, which also turns on Baseten decision models.

### Local decision models today

- A decision is a `DecisionRequest` (`crates/biorouter/src/decision/types.rs:296`, with
  `deny_unknown_fields`) of named questions over one `DecisionContext` (250: `Text`, `Json` or
  `Messages`, where a `ContextMessage` (241) holds a role and a string). There is no image input.
- `DecisionCaps` (`decision/model.rs:23`) holds `kinds`, `max_questions`, `context_tokens`,
  `max_concurrency`, `max_request_bytes` and `local`. `LOCAL_CONCURRENCY` is 2 (42).
  `model_in_words` (135) and `place` (150) describe a model to a person.
- `ConfiguredDecisionModels` (`providers/decision/catalog.rs:729`) opens two provider ids,
  `BASETEN_DECISION_PROVIDER` (48) and `OLLAMA_DECISION_PROVIDER` (49), both through one
  `SystemOneAdapter` (`providers/decision/system_one.rs:78`) that differs by `SystemOneFlavor`
  (54: `Baseten`, `Ollama`). `build_state` (523) writes the request's state.
- The provider id is matched by name in many places: `DECISION_CHAT_PROVIDERS` (`chat.rs:53`, an
  array of two), `is_unmetered_decision_provider` (71), `declared_axes` (134, a match on
  `DecisionChatKind`), `declared_name` (`privacy/decision_axes.rs:674`, a match on the id
  string), and 37 non-test Rust files that name `ollama_decision`. On the renderer:
  `decisionWire.ts`, `decisionWords.ts`, `providerOrdering.ts`, `SwitchModelModal.tsx`,
  `DecideToolSummary.tsx`, `FirstRunPrivacyNotice.tsx`, `decisionFixtures.ts` and `types.gen.ts`.
  `privacy_guard_wiring.rs` names neither decision provider id.
- `POST /decisions/decide` (`routes/decisions.rs:1578`) asks only the daemon secret. With a
  `session_id` it asks `reach_chat` first (the transcript gate's refusal, word for word), and the
  service's `privacy_allows` then refuses a decision model whose tier may not read that chat
  (Gate H's downward half). With no `session_id` the request carries only the caller's own
  context; no chat is read.
- The chat sidecar (`providers/llamacpp_sidecar.rs`) is one process: port 11543 (line 57), one
  `static SIDECAR` (349), one `SIDECAR_API_KEY` (354), orphan reaping in `reap_orphans` (1906). It
  always passes `--no-mmproj` (1494). `ensure()` kills the running child when the model differs,
  so a decision model there would stop the chat model.
- `MODEL_CATALOG` (`providers/llamacpp.rs:233`) pins each chat model's file, size and SHA-256
  (fields at 255 and 300), but `cached_file_matches` (`llamacpp_sidecar.rs:1436`) checks the size
  only, warns on a mismatch and uses the file anyway. The SHA-256 is never checked. A person who
  installed a chat model before this design therefore may hold a file that matches the size but
  not the hash, and it works today.
- A launch may also use the GGUF layer of an Ollama pull. Ollama stores each layer as a blob named
  by its own SHA-256, which Ollama checked when it pulled it. That digest belongs to Ollama's
  published layer and need not equal the Hugging Face file's pin.
- llama.cpp's `/v1/systemone` endpoint exists at the pinned b11429. The b12977 branch
  (`platform/llamacpp-b12977`, four commits: the pin, `--hf-file`, flags, docs) moves to the
  first release with the Clef-Flash ARM CPU fix (#32962); it adds no SHA-256 check.
- At b12977, `/v1/systemone` takes `files` (aliases `images`, `audio`) as data URLs placed before
  the state, answers 501 to an image when no projector is loaded, and requires the whole prompt in
  one micro-batch (`--ubatch-size`); a `clef` server serves only that endpoint. `-hf` downloads a
  repository's projector unless `--no-mmproj` is passed, and takes no revision. `-mu` and `-mmu`
  take a download URL for the model and the projector, and `--offline` forces the cache.

### Today's surfaces

- The CLI has `biorouter models current|providers|list|set|local …|decision …` (`ModelsCommand`,
  `cli.rs:1201`, handler at 4070). `biorouter configure` asks for keys in-process with
  `cliclack::password`. `biorouter decide` is `commands/decide.rs`.
- In the desktop:
  - The sidebar's Components list is `componentItems` in `AppSidebar.tsx:119`, ending with
    Applications (158-159, already labelled "Applications"). The app's routes for applications,
    knowledge and dictionary are at `App.tsx:845-852`.
  - Settings › Models is composed in `components/settings/models/ModelsSection.tsx`:
    `ModelSettingsButtons` (113: default model, `DefaultWorkerModelRow`, `CrewTaskModelRow`),
    `LocalModelInventory` (119), `SpeechModelSection` (123), then the danger zone (125).
    `DictionarySettingsRows.tsx` sits beside them.
  - Deep links are `SETTINGS_DEEP_LINKS` (`settingsSections.ts:112`), and the main process's
    `set-view` for models opens a Settings tab (`main.ts:9051`).
  - The provider catalog is `components/settings/providers/ProviderCatalog.tsx`.
- "Settings > Models" or "Settings › Models" appears in 28 lines across 13 files under `crates/`
  (including `MSG_INSTALL_SHELL` and `MSG_CHANGE_SHELL` in
  `crates/biorouter-cli/src/commands/dictation.rs:50,52`, which `tests/dictation_cli.rs` pins), 41
  lines across 33 files under `ui/desktop/src`, 60 lines across 19 files under `docs/`, 2 lines in
  CLAUDE.md and 1 line in `landing/`.
- `landing/app-mockups.js:103` holds the website mockup's sidebar list (`NAV`).

## Principles carried in

These rules come from the owner, from earlier records and from the shared controls guide. Each
one decides at least one detail below.

1. **User warns, agent never.**
   - The agent proposes; a person confirms each credential, each capability key and each action
     that sends a saved key, in a card.
   - A person who insists may proceed past a warning (owner, 2026-08-02). The agent never does an
     iffy thing on its own.
   - When a person types a key into the composer, Biorouter warns and lets them send anyway.
2. **The model never sees a secret.**
   - Values go from the card straight to the daemon.
   - The tool result names keys only, and a provider's rejection is stored as Biorouter's own
     fixed sentence, never the provider's words.
   - The output scanner (`guardrails/secret_output.rs`) still withholds provider-store values from
     every tool result.
3. **No agent door moves a chat's tier.** Gate A, Gate B's ratchet, SD-12's launch pin, SD-18 and
   DR-33 are untouched. Where this design reaches them, it calls their existing bodies.
4. **Every action that sends a saved key shows where it goes first.** The card or the page row
   names the provider, its tier and institution, and the address, with a plain warning line when
   the address is not the provider's default. Reads send nothing.
5. **Keep it simple.** An agent on the person's own computer forging approval or editing local
   files is not a threat this design defends against (owner, 2026-09-29). So there are no address
   records, fingerprints or retyped addresses: a card shows what the configuration says when the
   card is drawn, and the person decides.
6. **One rule per thing across surfaces.**
   - The Models page, desktop chat, the CLI and TUI, and `serve` show the same statuses with the
     same words, and a setup ends in the same check whichever surface started it.
   - A surface that cannot do something says so before anyone tries.
7. **Simplicity first in the interface.**
   - One primary action per row.
   - A click does the action.
   - Hover peeks and click pins (D-43).
   - No walls of text.
   - Red is rare.
   - Fills before lines.

## The Models page

### Where it sits

`AppSidebar.tsx` gains a row in `componentItems`:
`{ path: '/models', label: 'Models', icon: ENTITY_ICONS.model }`. `ENTITY_ICONS.model` is already
the Brain glyph used for models everywhere, so the page and every model chip share one glyph. The
row is last in the Components list, after Applications (decision 2). The route is `models`.

The page is `ui/desktop/src/components/models/ModelsView.tsx`, on `MainPanelLayout` and
`PageHeader` like Skills and Knowledge.

The header band holds:

- one primary button, **Check all**, which becomes **Stop** while any job the page started runs,
  and stops every one of them;
- a `⋯` menu with **Add custom provider…** and **Open provider documentation**.

### Sections

Every section is a heading over a list of rows that read apart by air and the hover wash
(`.br-rows-flat`). Each row has a name, a status chip and one primary action. Secondary actions
live in that row's `⋯` menu.

Every row that sends a saved key shows, under its name, the address the key goes to
(`api.openai.com`), drawn by one component, `ProviderLine`. When the address is not the
provider's default, a plain warning line follows ("Sends your key to proxy.example.org, not
api.openai.com."), in ink, not red. A custom provider whose `api_key_env` names a key another
provider declares gets a warning line too ("Sends the key saved for Anthropic.").

A row whose line warns asks once more when its **Check** is pressed: the row expands in place to
the warning text and two buttons, **Check anyway** and **Cancel**, with Cancel focused so Enter
does not send by accident. A row with no warning line checks at once, because the row already
shows its address and the click is the person's.

Every `/models/*` request the page makes carries `userActionHeaders()`, as every route that names
a private provider's details requires. Without it a private row comes back reduced (see "Proofs,
door by door").

1. **In use.**
   - Three rows: New chats (the default model), Default worker model and Crew task model.
   - Each shows the model with its tier mark and a **Change…** button.
   - The button opens the picker those rows already use (`DefaultWorkerModelRow`,
     `CrewTaskModelRow`, the default model control in `ModelSettingsButtons`). They are moved
     here, not rewritten.
2. **Chat models.**
   - The existing `ProviderCatalog` in page mode, with its Local · Institutional · Public tabs,
     its Llama Server and Ollama inline cards, and the AI agents group (Claude Code and Codex) in
     Public.
   - The tab order and the selected-tab rule stay as `docs/desktop-ui/provider-catalog.md`
     records them.
   - Downloaded local files (`LocalModelInventory`) sit behind a **Downloaded models (n)**
     disclosure under the Local tab.
   - Saving a provider's settings keeps today's order (candidate check, then save) and then
     starts the same check job a chat's setup ends in, for that provider. The row moves Checking…
     → Works, Limited or Needs attention, as it does after a chat's card.
3. **Decision models.**
   - One row per installed decision model, and an **Install…** action that opens
     `DecisionModelInstall`.
   - From PR 6, Clef 27B and Clef-Flash 9B on Llama Server have rows here whether or not they are
     downloaded: a **Download** action naming the size, the memory suitability, and an "Reads
     images" mark. Delete is in the row's `⋯` menu.
   - A line says a chat's monitors are chosen in that chat's Monitors dialog. That choice stays
     there because of DR-33.
4. **Speech models.**
   - `SpeechModelSection`, with its link to the Dictionary page; each installed model's row has its
     chip and **Check**.

### One status vocabulary

Every row uses `StatusPill`: words plus a glyph, neutral ink, and the failed glyph in ink, never
red.

| Status | Meaning | Primary action |
|---|---|---|
| Not set up | Required keys are missing, the runtime is missing, or the model is not downloaded | **Set up…**, **Install…** or **Download** |
| Not checked | Set up, but no check has run since Biorouter last changed its settings | **Check** |
| Checking… | A check is running for this row | none; **Stop** is the header's button for a page check, the chat's Stop for a chat's check |
| Works | The last check passed every step it ran | **Check** (in `⋯`) |
| Limited | The last check passed its required steps and warned at one, for example it answers but did not call a tool when asked | **Details…**, which pins the readout card with the warning's fix |
| Needs attention | The last check failed at a step | **Fix…**, which opens the step's fix |
| Signed out | A coding agent is installed but not signed in | **Sign in…** |

Pressing a chip opens a readout card, the same footer-card behaviour the composer uses:

- hover previews it after 300 ms;
- a click pins it;
- Escape closes it.

The card lists the last check's steps, each with an outcome glyph and one line. It also shows when
the check ran, the fix for the first failed or warned step, and a **Check again** button. The fix
is one sentence naming the setting or command; the detail sits in an InfoTip.

### When a result goes stale

- Results are kept one file per target under `<data>/models/checks/` (`<target id>.json`, without
  values), each written to a temporary file and renamed into place, so a writer never rewrites
  another target's result.
- **Configuration writes are observed, not listed.** PR 1 adds one observer to `Config`'s two
  write choke points, `save_values` (`config/base.rs:1772`) and `write_secret_values` (2648). It
  reports the names of the keys that changed, never their values. `model_setup` maps names to
  targets through each provider's declared `ConfigKey` list, the destination keys
  (`destination_keys.rs`) and `CAPABILITY_CONFIG_KEYS`; a custom provider's keys map to it through
  its file's `api_key_env` and `base_url`. For each target touched it writes a changed-at marker
  file beside the result and publishes a catalog change. Every route, card writer, approval and
  `biorouter configure` run therefore drops the result without a caller list to keep in step. The
  CLI registers the same observer at its start, so `biorouter configure` and
  `biorouter models setup` mark the file from their own process.
- **A check that started before the marker is discarded.** The check job records its start time;
  when it ends it writes its result only if the target's marker is older than that start, and
  otherwise reports "settings changed while checking; check again". No lock is needed: the marker
  and the result are separate files, and a rename is atomic.
- Writes that are not configuration keep one explicit call, `model_setup::changed(target,
  reason)`: local model downloads and deletes, decision model installs, speech model installs, and
  a coding agent CLI's update, which drops the agent's result and its profiles'. A census
  (`only_listed_writers_call_changed`) names those callers.
- The daemon reads the files on each status request, so the page sees a terminal's change at its
  next read.
- A change made outside Biorouter (a hand edit of `config.yaml`, an environment variable) is not
  noticed. The row keeps its last result and its age ("Works, checked 3 days ago"), and **Check
  again** shows the truth.

### Check all

**Check all** always opens a short popover under the button first, because one click sends many
keys to many addresses and costs a little on each paid provider.

- One checkbox per set-up target, checked by default, each with its name, its address and any
  warning line ("Example proxy: sends `ANTHROPIC_API_KEY` to proxy.example.org, not
  api.anthropic.com."; "Sends the key saved for Anthropic.").
- A cost line: "Sends one short request to each paid provider checked (about 300 tokens each)."
- Two buttons, **Check** and **Cancel**. Cancel holds the focus, so Enter does not send by
  accident.
- Left out of the list, with one line saying so: a local chat model a running turn is using ("in
  use by a chat"), and a Llama Server model that is not loaded ("not loaded; check it on its
  row"), because loading a 19 GB model to check it would stop whatever runs now.
- A row's own **Check** on a local model whose server is answering a chat waits behind that
  request's lease and says "Waiting for the chat's reply to finish" until it starts.
- A row's own **Check** asks again only when its line warns (see "Sections").

### What moves out of Settings, and what Settings links to

Moved to the page: the default model rows, local models, and speech models.

Settings › Models keeps two things (decision 3):

- one row, "Models now have their own page", with an **Open Models** button;
- the danger zone (Reset providers). Its `critical` button stays where `redIsRare.test.ts`
  expects it.

Links into the old sections keep working:

- Every key in `SETTINGS_DEEP_LINKS` stays and redirects to the matching `/models` anchor. Those
  keys must never be renamed or dropped.
- The main process's `set-view` for `models` goes to `/models` (`main.ts:9051`).
- `ConfigureProvidersRoute`'s Back goes to `/models`.

Settings › Chat › Capabilities gains a **Model setup** switch for the `models` capability, beside
Crew's.

Every user-facing string that says "Settings > Models" or "Settings › Models" becomes "Models >
…", across the counts measured above. A guard test fails on any new occurrence outside the danger
zone.

### On a `biorouter serve` browser

Under SD-18, the page uses the provider routes as the Settings catalog does today
(`providersAreHostManaged()` decides). The modal's own candidate check (`/config/check_provider`)
is unchanged.

**Check** and **Check all** work once SD-22 is recorded (decision 4), with one limit: a check of a
private provider needs private standing, the same `HttpCaller` answer that lets a caller list a
private chat (the user-action proof, a stated private `X-Caller-Provider`, or SD-10's private
operator tier). So:

- on a page whose operator's configured model is Private, every row checks;
- on a page whose operator's model is Public, a private row's **Check** is replaced by a line:
  "Check it from the Biorouter app, or run `biorouter models check <id>` on the server". Check
  all leaves those rows out of its list and says so.

Install, sign-in and Ollama download rows show the command to run on the server, with no button,
and say so: "Run this on the server: `…`".

## The chat tools

### The `models` capability

- **Registration.** A new platform extension `models` in `PLATFORM_EXTENSIONS`, the eleventh, on
  by default and treated as a capability, like Crew (decision 7):
  - listed in Settings › Chat › Capabilities;
  - refused by `capability_management_refusal`;
  - left out of the agent's extension listings;
  - refused by name at the workspace doors (`workspace_set_tools`).
- **Tools.** `models__read` and `models__change`, both `{action, params}`, both with a `describe`
  action that lists the actions and their arguments. The pattern is Crew's.
- **Code.** The core side is `crates/biorouter/src/model_setup/tool_host.rs`: a `ModelSetupHost`
  trait with `install` and `get`. The client is `crates/biorouter/src/agents/models_extension.rs`.
  The daemon's host is `crates/biorouter-server/src/routes/models_tools/mod.rs`, installed at
  daemon start next to Crew's host. It calls the same service functions as the HTTP routes.

**Who is offered the tools.**

- Only `SessionType::User` chats, and only when a host is installed. Subagents, scheduled runs,
  application chats, hidden sessions and terminal sessions never see them.
- A Crew-scoped chat never sees them. Gate B-1's allowlist (`scoped_tool_allowed`) already
  withholds every tool but Crew's worker tools and the checklist, at listing and at dispatch, so
  no edit to that list is needed. A test pins it, because a Crew chat's model is fixed by its
  access and the `set_*` actions govern which model sees workspace data.
- A decision chat never sees them, because it takes no tools.
- `models__change` also needs `user_proof_available()`. So it is withheld on `serve`, on ACP and on
  a desktop daemon whose user-action key failed to arrive.
- In the in-process CLI and TUI a read-only core host is installed. `models__read` works there and
  `models__change` is withheld.

**Privacy class.** `models` is not in the private registry, so `resolve_extension` classes it
Public and Gates C, E and F offer it in public and private chats alike. This is deliberate: the
owner's first direction is a chat on Claude Code or Codex (Public) setting up Versa (Private).
What crosses into a public chat is limited by the host, not by the gates:

- the model learns key names and outcomes only, as in every chat;
- for a call admitted on a Public capability (`PersonToolCall.capability`, sampled once at
  dispatch), private providers' rows are reduced as "Private providers in a public chat" below
  says (decision 11). A bridged Claude Code or Codex chat is a Public capability, so the same rule
  covers it.

When `models__change` is withheld, the extension's instructions tell the model to say where setup
works instead:

- "the Models page in this browser" on `serve`;
- "`biorouter models setup <provider>`" in a terminal;
- "the Biorouter app" in Jupyter AI.

**Other wiring.**

- `models` is added to `is_not_counted_by_the_delegation_gate`, beside spawn, `decisions`,
  `dictionary` and `browser`. Otherwise a default-on capability would enable delegation in every
  chat by itself.
- It is added to `CODING_AGENT_BRIDGE_POLICIES` with both tools bridged, so a Claude Code or Codex
  chat can set up models the same way. Through the bridge, a card's wait is capped at the bridge's
  remaining deadline (570 s). When the cap is reached, the card is withdrawn and the result says
  so plainly.
- `direct_person_tool_refusal` refuses every `models__read` and `models__change` call on
  `/agent/call_tool`, because their cards need a turn and their privacy reduction needs an
  admitted capability.

The extension's instructions to the model are short and fixed:

- never ask the person to paste a key into the chat; use `models__change set_up_provider`, which
  opens a password box;
- report a failed check with the fix line the result gives;
- one card at a time;
- to update an installed Claude Code or Codex CLI, use `extensionmanager__update_coding_agent_cli`
  (from PR A); `models__change` has no update action. If PR A has not merged when PR 4 is ready,
  PR 4 ships without this line and PR 5, which builds on PR A, adds it;
- after `switch_chat`, finish the reply; the new model answers the next message.

### `models__read` actions

No read action sends a request to any provider, raises a card, or spawns a vendor CLI unless
asked.

| Action | Params | Returns |
|---|---|---|
| `describe` | none | Actions, arguments, and the providers, agents and runtimes this machine knows |
| `status` | `{ include_unconfigured?: bool, refresh_agents?: bool }` | One row per target: kind, id, display name, tier and institution, configured or installed or signed in, the address its key goes to and whether it is the default, last check outcome and age, and what it needs next (`needs_keys: [names]`, `needs_install`, `needs_sign_in`, `needs_download`) |
| `models` | `{ provider }` | That provider's declared catalog, from its metadata and the live catalog Biorouter already ships (`live_catalog::merged_models`, `live_catalog.rs:463`), with no request to the provider. A live listing stays on the page's model picker, which a person opens |
| `chat` | none | This chat's bound provider and model, its classification, and the models a switch may move to (those whose tier is at least the chat's classification) |
| `checks` | `{ job_id? }` | The last results, or one running job's progress |

Coding-agent sign-in state comes from the cached probe `/coding_agents/status` uses.
`refresh_agents: true` refreshes it, which spawns the vendor CLI locally and sends no credential
Biorouter holds. Once PR A lands, `status` also reports the CLI version PR A records.

### Private providers in a public chat

For a call admitted on a Public capability, each private-tier target is reduced to what the
public catalog already says plus its coarse state:

| Kept | Withheld |
|---|---|
| id, display name, tier, institution | addresses and hosts, and whether they are the default (shown as "set up" or "not set up") |
| Not set up, Not checked, Works, Limited, Needs attention | configured model names and deployments |
| `needs_keys` names (from the catalog) | AWS profile and region values |
| last check age | step sentences and fix lines, replaced by "Open Models > Chat models for details" |

A public chat can still set up a private provider: the card is shown to the person with the full
address, and the result the model reads is the reduced one. A private chat sees everything, as the
page does.

- **One reduction.** A single core function, `model_setup::reduce_for(row, standing)`, produces
  the reduced row. The tool host calls it with the call's admitted capability, and the
  `/models/status` and `/models/checks/{id}` routes call it with the `HttpCaller`'s standing, so
  the chat and the routes can never reduce differently.
- **Every result, not only reads.** `set_up_provider`'s result, `check`'s result and every
  `set_*` action's result pass through the same function for a Public capability. Where a result
  would name an address (for example "could not reach the address"), the reduced form says "could
  not reach the address shown on the card".
- **Bridged chats.** A Claude Code or Codex chat's call through the tool bridge is admitted on a
  Public capability, so its results are the reduced shape too
  (`a_bridged_set_up_provider_result_is_the_reduced_shape`).
- **A keyless `serve` daemon.** `models__read` is offered there (only `models__change` is
  withheld), and it follows the chat's own admitted capability, as every chat does. It does not
  take SD-10's operator standing: SD-10 widens HTTP listings for the person at the page, not what
  a chat's model may read. A public chat on such a daemon reads reduced private rows; a private
  chat reads them whole (`models_read_on_a_keyless_daemon_follows_the_chats_tier`, in its own
  binary).
- **What this is not.** It is consistency, not a barrier. `GET /config`
  (`config_management.rs:1506`) and `POST /config/read` (1276) already return every non-secret setting, addresses included, to
  any caller holding the daemon secret, and a public chat's shell can recover that secret (the
  2026-09-29 ruling treats that local forgery as accepted). The reduction stops a public model
  from reading private addresses in its ordinary results; it does not close that residual, which
  stays with DR-14's deferred filesystem deny and the secret-holder rule (no issue is filed for it;
  "Follow-ups" lists it).

### `models__change` actions

The model supplies only identifiers drawn from the catalog: a provider id, a model name, an
installer target from a closed list. It never supplies a value, a command, a URL or prose for a
card.

The host writes each card's text from daemon data:

- the provider's display name;
- its tier and institution;
- the address a key goes to, with the warning line when it is not the default;
- the size of a download;
- what else a change touches (below).

An installer's command is not daemon data on the desktop: the card asks main for it (see "Step
cards for installs and sign-in").

Only one model card may be open in a chat at a time. A second call while one is open returns "A
card is already open in this chat."

| Action | Params | Card | What happens after the person confirms |
|---|---|---|---|
| `set_up_provider` | `{ provider, model? }` | Secret card, destination `Provider { provider }`, fields from the provider's `ConfigKey` list with daemon defaults filled in; address fields show the configured value or the default, editable, with the warning line when it is not the default | A candidate check runs; then the save; then the Reply and Tool call checks (next section). Returns key names and the check result |
| `check` | `{ targets?: [{ provider, model? }] }` (all set-up targets when absent) | Approval card listing each target with its address and any warning line (decision 6) | Starts one check job; progress in the tool row; returns results |
| `set_default` | `{ provider, model }` | Approval card: "New chats will start on X (tier)", with X's address line | `write_default_provider`, the write half of `/config/set_provider` extracted in PR 3. It writes `BIOROUTER_PROVIDER` and `BIOROUTER_MODEL` and nothing else: it never calls `adopt_person_provider_choice`, so SD-12's launch pin and SD-10's served standing are untouched (see the safety review) |
| `set_worker` | `{ provider, model }` or `{ clear: true }` | Approval card with the address line | One write of `BIOROUTER_WORKER_PROVIDER` and `BIOROUTER_WORKER_MODEL`, both or neither |
| `set_crew_task_model` | `{ provider, model }` or `{ same_as_new_chats: true }` | Approval card with the address line | The `CREW_TASK_MODEL` write `CrewTaskModelRow` makes |
| `switch_chat` | `{ provider, model }` | Approval card: "This chat will use X (tier) from your next message", X's address line, then DR-26's warning for X when there is one, then "Ends Biorouter Copilot's and the Biorouter Browser's permission in this chat" for whichever grant is active. The card's tier, institution and DR-26 line come from a metadata preview that builds no provider and sends nothing (see the safety review) | Gate A's body, run with `BindStanding::from_approved_card(ProvenApproval)` (see the safety review). The result carries the bind's DR-26 notice verbatim |
| `remove_provider_key` | `{ provider }` | Approval card: "Removes the saved key for X." then one line per thing that stops working: the default model, the worker model, the Crew task model, Baseten decision models, and "chats on X (n)" | Removes that provider's secret keys only |
| `install` (PR 5) | `{ target: claude_code \| codex \| ollama \| node }` | Install step card (below) | The person's click runs the installer; the call waits and re-checks |
| `sign_in` (PR 5) | `{ agent: claude_code \| codex }` | Sign-in step card (below) | The person signs in in a terminal; the call waits and re-checks |
| `download_local` (PR 5) | `{ runtime: llama_server \| ollama, model }`, a catalog name only | Approval card naming the download size | Llama Server ensure, or the Ollama pull service, with progress |
| `install_decision_model` (PR 5) | `{ name }`, from the one installable list | Approval card naming the size, the runtime and, for Llama Server entries, the image projector and the memory suitability | The `/decisions/models/install` installer. An Ollama entry passes the Ollama checks before its card; a Clef entry asks no Ollama, and a computer without a llama-server binary is told so before any card. It reads the one installable list, so it covers PR 6's Clef entries |
| `install_speech_model`, `select_speech_model` (PR 5) | `{ id }` | Approval card | The dictation service functions. The card is proof-backed, so the route's two person checks, `model_change_refusal` and `browser_install_locked`, do not run again after Allow (`SpeechModelChanger::ApprovedCard`); the managed policy, engine, catalog and running-install checks do. A keyless daemon never offers `models__change`, so the browser lock has nothing to add |

There is no action that sets a chat's decision models, phase gates, classification or
`public_basis.v1`. There is also no action for custom providers or for an address on its own: a
base URL or host is entered on the page or in a card's address field, by the person.

### Where a key goes

`crates/biorouter/src/model_setup/destinations.rs` answers one question for every target: where
would its key go? `describe(target) -> Destination { host, default, key_names, note }`:

- `host`: the address the target's destination keys (`is_destination_key`) resolve to now, from
  the configuration or the provider's default. For a custom provider it is its `base_url`; for
  Amazon Bedrock, the regional endpoint and the profile name.
- `default`: one of three answers, from `declared_defaults` (moved from
  `routes/config_management.rs` into core in PR 1, where `destination_change_refusal` keeps
  calling it):
  - `Default`: every destination key equals the default the provider declares;
  - `NotDefault { default_host }`: at least one does not;
  - `NoDeclaredDefault`: the provider declares no default for its address, as with Azure OpenAI's
    endpoint (the person's own resource) or a custom provider's `base_url`.
- `key_names`: the secrets it sends. For a custom provider, the key `api_key_env` names.
- `note`: one plain line or none:
  - "Sends your key to X, not Y." for `NotDefault`;
  - "Sends the key saved for Anthropic." when a custom provider's `api_key_env` names a key
    another provider declares.

`NoDeclaredDefault` gets no warning line, only the host. There is nothing to compare against, so
for those providers the shown host is the only thing that tells the person where the key goes.
That is accepted under the simplification ruling (decision 10 reversed: no records of past
destinations, no retyping); the card never claims an address is "usual" or trusted, it only names
it.

Where it is shown:

- `ProviderLine` on every Models page row that sends a key, and in the Check all popover;
- every `models__change` card that names a provider, and the provider credential card;
- `biorouter models check` prints each target's address and note, and asks y/N before sending
  whenever a target has a note (an address that is not the default, or another provider's key),
  unless `--yes` is given.

Two small rules keep a card truthful:

- The check that ends a setup card needs no second card: the person has just seen the address and
  typed the key.
- **A card's confirm compares against what the card drew.** When the host draws a card it keeps a
  snapshot, in the parked request and never in the conversation, of everything that decides where
  a key goes: every destination key of the target, `AWS_PROFILE` and `AWS_REGION` where the
  provider reads them, a custom provider's `base_url` and `api_key_env`, and the key names. At
  confirm it reads them again and compares the two. If any differs, nothing is sent and the
  result says "The address changed after this card opened. Ask again to see the new one." A
  re-read that only compares the host it shows would miss a profile or region change that moves
  the endpoint without changing the text.

This adds no new sender and leaves the existing ones as they are. Every chat on a provider and
the page's model pickers still follow `config.yaml`, as `get_provider_models`'s comment records.
DR-14 is neither widened nor closed. In a public chat, the address stays with the person: the
card shows it, and the model's reduced result does not.

### The provider credential card

There is one new destination variant, `SecretDestination::Provider { provider }`, in
`message.rs`. Its writer is `crates/biorouter/src/model_setup/credentials.rs`, in the core crate
because `resolve_trusted_sessionless_secret` is `pub(crate)`.

**Who may mint it.** Today the destination rides in the caller's `CredentialSpec`, so any caller
of `park_credentials` could name any destination. The `Provider` variant is narrower:

- It is constructed in exactly one function, `model_setup::credentials::park_provider_card`,
  which parks the request and records it in a registry keyed by request id and bound to the
  session and the provider the host drew it for.
- `submit_credentials` refuses a `Provider` request the registry does not hold, or one whose
  session or provider differs from the binding, before it reads any field.
- The extension install path cannot carry it: `request_credentials` takes an extension's own
  destination type, which has no `Provider` arm (`an_extension_install_card_cannot_carry_provider`).
- A census (`only_park_provider_card_constructs_the_provider_destination`) fails on a second
  construction site.

**Which fields it may carry.** Program and certificate path keys are never card fields:
`CLAUDE_CODE_COMMAND`, `CODEX_COMMAND`, `BIOROUTER_CA_CERT_PATH`, `BIOROUTER_CLIENT_CERT_PATH`,
`BIOROUTER_CLIENT_KEY_PATH` and `LLAMACPP_EXTRA_ARGS`. A path that names a program or a
certificate is set on the page, where the person types it, never in a card a model asked for.

**One destination rule.** `leaves_destination_unchanged` and `declared_defaults` move from
`routes/config_management.rs` into core in PR 1. `/config/upsert`, `/config/remove` and the card
writer all call the same functions; the writer passes its proven submit as the proof, as the
routes pass theirs. A census (`destination_rule_has_one_definition`) fails on a second copy.

The writer:

1. Accepts only keys in that provider's `ConfigKey` list. Others are dropped, as
   `submit_credentials` already does.
2. Refuses any key in `privacy::CAPABILITY_CONFIG_KEYS`. A card never carries `BIOROUTER_PROVIDER`,
   `BIOROUTER_MODEL`, `OLLAMA_HOST` or `LLAMACPP_EXTERNAL_HOST`. Those move only through
   `set_default` or the page's proven routes. A remote Ollama host or an external Llama Server is
   set on the page.
3. Takes each address field as submitted. The field starts with the configured value or the
   provider's default, and the person may edit it. The candidate check and the save use the value
   in the field, so the key goes where the card showed it would. A destination key is written only
   through this proven submit or the page's proven routes.
4. Runs a **candidate check** with the typed values before saving. It is the one core function
   `model_setup::checks::candidate`, which `check_provider`'s candidate arm also calls. It answers
   `Accepted`, `Rejected { class }` or `Unreachable { class }`:
   - `Rejected` keeps the card open and saves nothing. The note stored in the conversation is a
     fixed sentence plus the error class: "Versa API Azure did not accept this key
     (authentication error)." The provider's own words never enter the conversation. The HTTP
     response to the card's submit may carry them for the person, in an InfoTip the renderer
     shows and never stores.
   - `Unreachable` keeps the card open with two buttons, **Save anyway** and **Try again**, and
     the address it could not reach.
5. Saves secret keys through `Config::set_secret` and setting and address keys through
   `Config::set_param`. The Config write observer drops the provider's stored check result; the
   writer makes no separate call.
6. Resolves the parked call with key names, then runs the Reply and Tool call checks.

Card fields and the route:

- Each field carries a display hint, `kind: secret | setting | address`, so an endpoint or a
  region is shown in clear while a key is masked. The writer ignores the hint and decides from
  `ConfigKey` and `is_destination_key`.
- `POST /action-required/secrets` keeps `user_action_proof` unchanged. Its response gains two
  statuses, `rejected` and `unreachable`, each with the fixed sentence (and, for the person only,
  the provider's text).

`SecretRequestCard.tsx` gains:

- `ProviderLine` in the title area: the provider's name, tier mark, institution, the address, and
  the warning line when it is not the default, updated as the person edits the address field;
- the rejected and unreachable states, as a quiet note under the field (ink, not red);
- unmasked setting and address fields.

`collect_secrets` in the CLI prints the same title, address line and sentences, prompts for each
address with the current value as the default, and asks again after a rejection.

The page's provider modal uses the same rule: its candidate check calls the same core function,
an unreachable address offers the same two buttons, and `ProviderLine` sits under the address
field.

### Step cards for installs and sign-in

These arrive in PR 5. There is one new card type, `ActionRequiredData::ModelStep`, shaped like
`CrewStep`. It holds no input and can only be dismissed.

- `Install { target, display_name, requires_sudo, download_url?, command_for_server }`.
  - The daemon names only the target. On desktop the card asks main (`dep:check`) for that
    target's `installCmd`, shows that command, and its **Install** button calls
    `window.electron.installDependency(name)`, which runs that same entry. What the card shows is
    what runs.
  - The card says where it runs: "Runs on this computer."
  - The button is shown only when main started the daemon itself. With an external backend, or
    when main's list has no entry for the target (an older app beside a newer daemon), the card
    shows `command_for_server` as text to run in a terminal, with no button.
  - A command that needs `sudo` shows **Open in terminal** instead of a button.
  - Ollama on macOS and Windows has no runnable command. Its card shows **Open the download page**
    (`download_url`) and waits for `ollama` to appear.
- `SignIn { agent }`. On desktop the card renders the existing signed-out body of
  `codingAgentControls.tsx` (the command, the terminal option and **Recheck**). The vendor's
  sign-in stays the person's.
- The card follows WI-17 exactly as `CrewStepCard` does: it draws its buttons only while the
  daemon waits on it (live stream, not ended, turn running). Read back in History, an imported
  file, a forked or shared chat, or after the turn ends, it draws one fixed line and no button.
  The daemon never stores a waiting step card.
- The parked call re-probes until the target is found, the card is dismissed, or 15 minutes pass:
  - `system::status_of(name)` for installs, on the daemon's computer, which is the computer that
    will run the provider;
  - discovery and the sign-in probe for coding agents.
- `POST /action-required/model-step/dismiss` asks `session_reach`, as `dismiss_crew_step` does.
- In the CLI's shared-daemon chat, `commands/model_step/` (beside `commands/crew_step/`) prints the
  command from the CLI's own `biorouter::system` spec, asks y/N and runs it with inherited standard
  input and output. A `sudo` command is printed for the person to run.

### PR 5 and the coding-agent update action

PR A (`platform/codex-live-models`, from the coding-agent models design) lands first and gives
the coding-agent rows their live model list and an update action. PR 5 builds on it this way:

- **Updates are PR A's.** PR A adds `coding_agent/update.rs` (`update_cli(kind, cancel) ->
  UpdateOutcome`), the proof-backed `extensionmanager__update_coding_agent_cli` tool (withheld on
  `serve`, added to the bridge's extension manager allowlist), `POST
  /coding_agents/{provider}/update` (user-action proof; the served person is not admitted) and an
  **Update** secondary button on an installed row. PR 5 adds no second update path: `models__change`
  has no update action, and the `models` instructions name PR A's tool.
- **Install hints read the spec.** PR 5 adds `claude`, `codex` and `ollama` specs to `system.rs`,
  and `discovery::install_hint` reads them. That function sits beside PR A's `BinaryStamp`,
  `version_line` and `CodingAgentKind::update_args()` in `discovery.rs`, which PR 5 does not
  change.
- **The model list follows an install.** When a step card's re-probe finds a newly installed CLI,
  the host calls PR A's catalog invalidation and refresh in `coding_agent/catalog.rs`, so the
  coding agent's models appear without a restart.
- **One row, two buttons.** In `codingAgentControls.tsx`, PR 5 adds **Install** on the
  not-installed row; PR A's **Update** stays on the installed row. PR 5 rewrites the comment at
  lines 433-436 and PR A's CLAUDE.md bullet ("Installing is still shown, never run") to say
  installing runs after a click in a card that shows the command. `copy.ts` gains the Install
  strings beside PR A's Update strings.
- **Branching.** PR 5 branches from `main` after PR A and PR 4 have merged. It never stacks on
  PR A's branch.

### Proofs, door by door

| Door | Keyed daemon (desktop, the CLI's shared daemon) | Keyless `biorouter serve` |
|---|---|---|
| `GET /models/status` | Daemon secret. Private rows whole only with private standing (`HttpCaller` admits Private: the user-action proof or a stated private `X-Caller-Provider`); otherwise reduced by `reduce_for`. Never a value | Daemon secret (the served page holds it). Private rows whole only with private standing, here SD-10's private operator tier; otherwise reduced |
| `POST /models/checks` | Daemon secret plus `provider_choice_proof` (on a keyed daemon this is `user_action_proof`). A private target also needs private standing | Daemon secret plus `provider_choice_proof`, which admits the served person once SD-22 is recorded. A private target also needs private standing (SD-10's private operator tier); otherwise refused with a sentence |
| `GET /models/checks/{id}` | Daemon secret; private targets' steps and fix lines reduced without private standing | Same |
| `POST /models/checks/{id}/cancel` | The same proof and standing as starting that check | The same proof and standing as starting that check |
| `/active_work/{id}/cancel`, chat-started check | `work_reach` on its chat, unchanged | `work_reach`, unchanged |
| `/active_work/{id}/cancel`, page-started check | `work_reach` with no chat: only the proven desktop or an admitted caller | Refused by `work_reach`; the page uses `/models/checks/{id}/cancel` |
| `POST /ollama/pull` (PR 5) | Daemon secret plus `user_action_proof`. A catalog name only, and only into an Ollama on this computer | Refused with a sentence; the row shows `ollama pull <name>` to run on the server |
| `POST /decisions/models/install` (PR 6 adds Llama Server entries) | Daemon secret, catalog names only, unchanged | Same |
| `POST /action-required/secrets`, provider destination | `user_action_proof`, unchanged | Never raised, because `models__change` is withheld; the route itself is unchanged (decision 5) |
| Tool confirmation for a `models__change` approval | `requires_user_proof: true`, resolved only by a proven surface (`DecisionAuthority`), unchanged | Never raised |
| `POST /action-required/model-step/dismiss` (PR 5) | Daemon secret plus `session_reach` | Never raised |
| `models__read` | A `User` chat with a host installed, not Crew-scoped; reduced for a Public capability | Offered, with the same reduction |
| `models__change` | Offered when `user_proof_available()`; every action parks a proof-backed card | Withheld |
| `/agent/call_tool` naming either tool | Refused | Refused |
| Desktop install click (IPC `dep:install`) | Renderer to main; no daemon door | No button |
| `biorouter models status`, `check`, `setup` (in-process) | The person's own terminal process, as `biorouter configure` is today | Not applicable |

A check sends a saved credential to its provider, which is why it asks the same proof a live
`check_provider` asks. SD-18 says no route admits the served person without a new record, so
admitting it on `/models/checks` is a new record, SD-22, written in PR 1.

SD-22 is narrow. It admits the served person to start, read and cancel checks of **public**
targets on proof alone. A private target also needs private standing, which on a keyless daemon
is SD-10's operator tier: the person at a page whose configured model is Private may check private
providers, and the person at a page whose model is Public may not (the row says to check it from
the app or with `biorouter models check` on the server). SD-22 therefore grants nothing SD-10 does
not already grant for listings, and a caller holding only the secret gets reduced rows and no
private check. The served person stays refused on the chat's secret card and on `/ollama/pull`.
Its tests live in their own binary, `models_checks_no_user_key`, because the user-action digest
and the served operator are process-global.

## Verification

### What one check does

`crates/biorouter/src/model_setup/checks.rs` defines one record shape for every kind:

```rust
pub struct ModelCheck {
    pub target: CheckTarget,        // kind: Chat | CodingAgent | Decision | Speech; provider; model
    pub outcome: Outcome,           // Passed | Warning | Failed | Skipped
    pub steps: Vec<StepResult>,     // name, outcome, one-line sentence, elapsed
    pub fix: Option<String>,        // one sentence naming the setting or command
    pub checked_at: DateTime<Utc>,
}
```

`Outcome` maps onto the chip: Passed is Works, Warning is Limited, Failed is Needs attention, and
Skipped (a check that did not run, for example a stopped job) leaves the previous result in place.

| Kind | Steps, in order |
|---|---|
| API chat providers (Versa Azure, Versa Bedrock, Azure OpenAI, Amazon Bedrock, Baseten, OpenAI, Anthropic, Google, OpenRouter, custom) | **Built**: `create_with_default_model` or the named model under saved config. **Credentials**: `check_credentials()`, where the provider implements it. **Reply**: one completion with a fixed prompt ("Reply with the word OK."), 64 output tokens; passes on non-empty text. **Tool call**: one request offering only the sample `get_weather` tool from `provider_test.rs`, with the fixed prompt "Use the get_weather tool to get the weather in San Francisco." and 256 output tokens; passes on a `ToolRequest` naming `get_weather`. A text answer is a Warning ("answers, but did not call a tool when asked"), never a Failure |
| Coding agents | **Installed** (`discovery::resolve_configured`). **Signed in** (the status probe). **Reply** (one short turn with no tools). Tool call is Skipped, because tools reach the child through the bridge, which has its own tests |
| Ollama | **Ready** (`providers/readiness.rs`, including the model's `tools` capability). **Reply**. **Tool call** |
| Llama Server chat models | **Downloaded**. **Warm-up** (the `/llamacpp/warmup` body). **Reply**. **Tool call**. Check all skips a model that is not loaded ("not loaded; check it on its row"), because a cold load takes minutes |
| Decision models | **Decide**: one fixed decision through the `/decisions/decide` path; passes when a verdict parses. From PR 6, a model that reads images adds **Image**: one fixed yes-or-no question over a small test image compiled into the binary. An error (a 501, for example) is a Failure; a wrong answer is a Warning ("reads text, but did not seem to see the image") |
| Speech models | Installed and pinned, then the existing self-test worker role (no microphone) |

Results never hold a configuration value:

- A step's sentence is Biorouter's own, plus the provider's error class.
- A provider's response body is never copied.
- When a coding agent reports its plan's usage limit ("You've hit your weekly limit, resets Dec 10
  at 8am"), the step says which limit, with the class `rate_limit`, and the fix says when it
  resets. The time is the only thing kept from the vendor's text, and only when it reads as a time.
- A test seeds a secret and searches every serialized result for it, against a mock that echoes
  the key in its 401 body.

The check sends no chat content, but it does construct a provider and send to it, so it is
counted. Every check builds its provider through one function,
`model_setup::checks::build_for_check`, which calls the same constructor `check_provider` uses. The Gate H census in
`privacy_guard_wiring.rs` gains one row for `build_for_check`, saying it carries no conversation
and is reached only from a person's click, a confirmed card or the end of a setup card. The check
samples no `CallCapability`: it is not on a tool call's dispatch path, so it adds no site to the
`CallCapability::sample` census in `privacy_capability.rs`. The tool host's own calls are sampled
once at dispatch, as every tool call is.

### The check job

- **Where it runs.** `model_setup::checks::run(targets, cancel, on_progress)` runs inside the
  daemon.
  - At most four targets run at once.
  - Each step has its own timeout: Built 10 s, Credentials 20 s, Reply and Tool call 60 s each,
    coding agents 120 s. Llama Server uses its own idle bound, and a Llama Server decision model
    the first-call timeout PR 6 measures.
  - Local checks queue behind each sidecar's lease. A row's own check of a local model that a
    running turn holds says "Waiting for the chat's reply to finish" until its lease is granted;
    Check all leaves such a model out (see "Check all").
- **Active work.**
  - The job is registered under a new `ActiveWorkKind::ModelCheck` (`"model_check"`, prefix
    `check`). The DTO's `kind` is a plain string, so no generated or renderer type changes; the
    field's doc comment gains the new value.
  - A job started from a chat carries that chat's session id. `GET /active_work` lists it under
    the chat to whoever may read the chat, and the chat's Stop ends it: the tool call awaits the
    job with the turn's cancel token.
  - A job started from the page carries no session id, so it follows the existing rule for such
    rows: listed only to the proven desktop (or a caller stating a private capability) and
    cancelled through `/active_work` only by such a caller. The page's own **Stop** calls
    `POST /models/checks/{id}/cancel`, which is how a `serve` page stops it under SD-22.
  - There is no active-work panel in the renderer today, so nothing on the desktop depends on
    the listing. When the panel is built, `activeWorkUserProof.test.ts` already requires its
    calls to carry the proof.
- **Duplicate requests.** A second request for a target already being checked joins the running
  job. The job keeps a count of the callers waiting on each target. A caller that stops ends its
  own wait; a target is cancelled when no caller is left waiting on it, or when the cancel route is
  called.
- **Storage.** Results are kept one file per target under `<data>/models/checks/`, with a
  changed-at marker beside each, as "When a result goes stale" describes. A job writes a target's
  result only when the marker is older than the job's start. There is no scheduled re-check. A
  check costs a little, so it runs only when a person asks or right after a setup.

### Where results show

- **On the Models page.** A row's chip moves Checking… → Works, Limited or Needs attention without
  a reload. The readout card shows the steps.
- **In the chat.**
  - While running, the tool row shows "Checking 2 of 4: Versa API Azure, reply".
  - When done, it shows a compact list (glyph, name, one line). This is the same `ModelCheckList`
    component the readout card uses, so the two never differ.
  - The model gets the same list as text (reduced for a public chat) and reports the first fix.
- **In the CLI.** `biorouter models check` prints one line per step as it lands, then the list.
  It exits 1 when any target failed.

A failure always names its fix. Two examples:

- "Versa API Azure did not accept the key. Enter it again with Set up… (Models > Chat models)."
- "Codex is installed but signed out. Run `codex login` in a terminal."

## Orchestration and progress

The agent orchestrates with tools it already has, and nothing new runs a model in the
background.

1. `models__read status` tells it what is missing for the goal the person stated.
2. It plans with the todo extension: one item per card.
3. It raises cards one at a time and waits for each. A card is one step for the person.
4. Each setup ends with its own check. A final `check` card covers anything set up earlier in the
   session or changed on the page.
5. Failures come back with fix sentences. The agent retries only when the person acts on a card;
   it never loops on a refusal.

Checks run in one daemon job, not in subagents, for three reasons:

- a subagent needs Completely Autonomous mode;
- a subagent cannot raise a person's card;
- each subagent would spend a model turn to send what the job sends directly.

Subagents remain useful for read-only diagnosis of a failure (for example, reading a provider's
documentation). They never hold a credential.

Live progress needs three pieces of wiring:

- The `models` client implements `subscribe` and emits MCP `notifications/progress` keyed by the
  call's `McpMeta.progress_token`. The tool row already renders those. Where no token is present,
  the final list is all the chat shows.
- `CatalogChanged` gains a `models: bool` field, published by the Config write observer and by
  `model_setup::changed`. The Models
  page, the composer's model menu and Settings re-read on it. No new poller is added; the one
  Chromium connection the catalog feed already uses covers it. Changes made outside Biorouter are
  not noticed (see "When a result goes stale").
- The page polls one running job's results at 1 s while its own **Check all** is running, then
  stops.

## Every direction the owner listed

Each case says what the person does, what the agent does, and what is checked. "Card" means a
card the person must confirm.

### Claude Code or Codex already set up, now add an institutional or cloud API

**Versa Azure, Versa Bedrock, Azure OpenAI or Amazon Bedrock.**

- **Person:** asks ("set up Versa"), fills the password box, presses Save.
- **Agent:**
  1. `models__read status`;
  2. `models__change set_up_provider { provider: "versa_azure" }`;
  3. on success, offers `set_default` or `switch_chat` with a card each, only if the person asked
     to use it.
- **Checked:** Built, Credentials, Reply, Tool call.
- Amazon Bedrock's card asks for the AWS profile name and region. When the profile has no
  credentials, the check fails at Credentials with the fix "Run `aws configure --profile <name>`
  in a terminal". The `aws` CLI is in the dependency spec, so PR 5's install card can offer it.
  Biorouter never writes `~/.aws/credentials`.
- In a Claude Code or Codex chat the same tools arrive through the bridge. That chat is Public, so
  the model sees Versa's row reduced; the card shows the person everything.

### Versa or Bedrock already set up, now add Claude Code or Codex

- **Person:**
  1. presses **Install** in the install card, which shows the command it will run;
  2. signs in in the terminal the sign-in card opens;
  3. presses **Recheck** or waits.
- **Agent:**
  1. `models__change install { target: "claude_code" }`;
  2. `sign_in { agent: "claude_code" }`;
  3. the check.
- Codex needs Node. When `node` is missing, the agent raises `install { target: "node" }` first.
- **Checked:** Installed, Signed in, Reply.
- These two providers are Public. A private chat cannot switch to them (Gate A refuses), and the
  result says why.
- When the CLI is installed but old, the agent uses PR A's `update_coding_agent_cli` tool, which
  raises its own proof-backed card.

### A public API key

OpenAI, Anthropic, Google, OpenRouter, Baseten:

- **Person:** says which provider and fills the box.
- **Agent:** `set_up_provider` for that provider.
- **Checked:** as for any API provider.
- A Baseten key also enables Baseten decision models. The result says so, and the decision row on
  the page moves from Not set up to Not checked.
- Key detection by paste (`/config/detect-provider`) stays on the page only. It sends the key to
  several vendors, which a chat should not do on its own.

### Ollama

- **Person:** downloads and runs Ollama's installer (macOS, Windows) or presses **Open in
  terminal** for the official script (Linux, which needs sudo). Then approves the model download,
  whose card names the size.
- **Agent:**
  1. `install { target: "ollama" }`;
  2. `download_local { runtime: "ollama", model: "qwen3.8:27b" }`, the recommended default from
     `/ollama/recommended`;
  3. the check.
- **Checked:** Ready (including the `tools` capability), Reply, Tool call.
- Installing Ollama itself stays a step the person takes on every platform; see "What is
  automated and what is not".

### Llama Server

- **Person:** approves the download (19 GB for the default).
- **Agent:** `download_local { runtime: "llama_server", model: "qwen3.8-27b" }`, then the check.
- **Checked:** Downloaded, Warm-up, Reply, Tool call.
- The card states the memory suitability from `/llamacpp/status`, and warns below 32 GiB. Per
  "user warns, agent never", the person may still proceed.

### Decision models for this computer

- **Person:** approves the install (size named).
- **Agent:** `install_decision_model { name }`. For Baseten decision models it uses
  `set_up_provider { provider: "baseten" }`.
- **Checked:** one decision.
- The agent does not attach a decision model to any chat. The result tells the person that a
  chat's monitors are chosen in its Monitors dialog (DR-33).

### Local Clef decision models with images (PR 6)

- **Person:** approves the download from the page's Decision models row or a card. The card names
  the size (Clef 27B: 19.5 GB plus a 0.63 GB projector; Clef-Flash 9B: 6.7 GB plus a 0.62 GB
  projector) and the memory suitability, counting the Llama Server chat model when one is
  configured.
- **Agent:** `install_decision_model { name: "clef-27b" }` (or `"clef-flash-9b"`), which reads the
  same installable list the page does.
- **Checked:** Decide, then Image.
- A chat on any model may then choose Clef in its Monitors dialog. A local loopback model is
  Private with no affiliation, so it never lowers a chat's capability.

### Default worker model and Crew task model

- **Person:** confirms a card.
- **Agent:** `set_worker` or `set_crew_task_model`.
- **Checked:** the target's last check is shown. If it has never been checked, the result offers a
  `check` card.

### Speech models

- **Person:** approves the install.
- **Agent:** `install_speech_model`, then `select_speech_model`.
- **Checked:** the self-test.

### Switch this chat

- **Person:** confirms "This chat will use X from your next message", having read X's address line
  and any DR-26 warning the card shows.
- **Agent:** `switch_chat`, then finishes its reply.
- **Checked:** the target's last check is shown with the result.
- A move to a model whose tier is below the chat's classification is refused by Gate A with its
  existing sentence.

### Every direction from the page

Every case above also works from the Models page without a chat, through the same service
functions, the same proofs and the same check at the end. That is what keeps the two surfaces
consistent.

### What is automated and what is not

This is the owner-facing summary of how far each direction goes.

| Direction | Done for the person | Still the person's own step |
|---|---|---|
| Add Versa Azure, Versa Bedrock, Azure OpenAI or a public API key | Card, check, switch | Typing the key |
| Add Amazon Bedrock | Card for profile and region, check | `aws configure` in a terminal; Biorouter never writes AWS credentials |
| Add Claude Code or Codex | Install after one click, check; update through PR A's card | Signing in to the vendor in a terminal |
| Add Ollama | Model download, check | Installing Ollama: the vendor's installer on macOS and Windows, a `sudo` script on Linux |
| Add Llama Server chat models | Download, warm-up, check | Nothing |
| Decision models on this computer | Install, check (Clef with an image step) | Nothing (the Ollama ones need Ollama) |
| Speech models | Install, select, self-test | Nothing |
| Default, worker and Crew task models | One card each | Nothing |

## Surfaces

| Surface | Read status | Set up keys | Approvals | Install, sign in | Checks |
|---|---|---|---|---|---|
| Desktop page | Yes | Yes (the provider modals: candidate check, save, then the check job) | No card; a row whose line warns confirms inline, and Check all opens its list | Yes (PR 5) | Yes |
| Desktop chat | Yes | Secret card | Cards | Step cards (PR 5) | Yes, with progress |
| CLI chat on a shared daemon (`session attach`, `send`) | Yes | `collect_secrets` | Existing approval prompt | `commands/model_step/` (PR 5) | Yes |
| In-process CLI and TUI chat | Yes (read-only host) | No; the model says to run `biorouter models setup <provider>` | No | No | `biorouter models check` |
| CLI commands | `biorouter models status` | `biorouter models setup <provider>` (reuses `configure`'s dialog, then the check) | y/N for any target with a note, unless `--yes` | `biorouter doctor --fix claude\|codex\|ollama` (PR 5) | `biorouter models check` |
| `serve` page | Yes; private rows reduced unless the operator's model is Private (SD-10) | Yes (SD-18) | As on the desktop page | Command shown, no button | Public providers once SD-22 is recorded; private ones only when the operator's model is Private |
| `serve` chat | Yes (reduced on a public chat) | No; the model points to the page | No | No | No |
| Jupyter AI (ACP) | Yes (reduced on a public chat) | No; the model points to the app | No | No | No |

## Safety review

1. **A secret reaching the model.**
   - Values go from the card to `POST /action-required/secrets` and from there to the store.
     Results name keys.
   - A rejection is stored as Biorouter's fixed sentence and error class. A provider that echoes
     part of the key in its 401 body never reaches the conversation; a test proves it with an
     echoing mock.
   - `secret_output.rs` withholds provider-store values from every tool result, including bridged
     ones.
   - A key typed into the composer is the remaining path. The composer warns before sending when
     a message matches a known key shape (`ui/desktop/src/utils/apiKeyShape.ts`, new in PR 4:
     `sk-`, `sk-ant-`, `AKIA`, Google's `AIza`, and the shapes `candidates_for_key` uses). It
     offers **Send anyway**, because the person decides (decision 8). The warning covers every
     way the composer sends (Send and Enter, the queue a send joins while a turn runs, and a
     steer), an edit to a queued message, and the in-place message editor, not attachments. A key sent anyway is an ordinary
     message: it is in the session database, transcripts, exports and shares, and the chat's
     provider has it. The output scanner reads tool results, not user messages. The live test's
     "the key is found nowhere" assertion holds for the card path only.
   - Logs carry target names and outcomes only.
2. **Sending a key to the wrong place.**
   - The model cannot write card text, choose an address, or prefill a value.
   - Every card and page action that sends a saved key shows the provider, its tier and
     institution, and the address, with a warning line when it is not the default. The person
     reads it and decides; a person who insists may proceed.
   - A card's confirm compares the card's snapshot (every destination key, `AWS_PROFILE`,
     `AWS_REGION`, `base_url`, `api_key_env`, key names) with a fresh read, and sends nothing if
     any of them changed after the card was drawn.
   - A row's own Check confirms inline when its line warns, and Check all always opens its list
     first.
   - A custom provider that would send another provider's key says so on its line.
   - Where a provider declares no default address (Azure OpenAI's endpoint, a custom provider's
     `base_url`), there is no warning line and the shown host is the only signal. The design says
     so rather than calling such an address usual; the owner's simplification ruling keeps it that
     way.
   - A model cannot mint the provider destination: only `park_provider_card` constructs it, the
     registry binds it to its session and provider, and program and certificate path keys are
     never card fields.
   - No read action sends anything: `models__read models` answers from the catalog Biorouter
     ships, not from the provider.
   - Destination keys still move only through a proven door: the page's provider routes or the
     card's proven submit.
   - The chat never creates a custom provider.
   - What remains is DR-14's: every existing sender follows the file. A planted address is shown
     to the person on every card and row, and the owner's 2026-09-29 ruling places editing local
     files outside this design's threats. This design does not widen DR-14 and does not close it.
3. **Moving a chat's tier.**
   - **`switch_chat`.** It runs Gate A's body, extracted from `update_agent_provider` into
     `bind_chat_provider(…, standing: BindStanding)` in PR 3 with no change in behaviour.
     - `BindStanding` is a newtype with private constructors: `from_headers`, used only by the
       route, and `from_approved_card(approval: ProvenApproval)`, added in PR 4 and used only by
       the models host.
     - `ProvenApproval` is minted in one place, `PendingUserActions::resolve_matching`
       (`pending_user_action.rs`), and only when a `ToolApproval` carrying `requires_user_proof`
       resolves Allowed under a `DecisionAuthority` whose `is_proven_person` holds. Its field is
       private, so no other crate can write one, and it carries the request id it answers, which
       the host checks against the card it parked. A census counts its constructor and
       `from_approved_card`'s callers.
     - A new census in `privacy_guard_wiring.rs` counts both `BindStanding` constructors.
     - The four census anchors on `update_agent_provider` keep their counts (see PR 3).
     - **`raise_baseline` keeps its place.** On a keyless daemon the route measures every move
       onto a private model from Public. The extracted body computes that baseline before it
       consults the standing, in the same order as today, and an ordering assertion in the route's
       test (`the_extracted_bind_measures_the_raise_before_the_standing`) fails if a later edit
       swaps them.
     - A raise needs the approved card (DR-16) and a lowering below the classification is refused,
       exactly as today.
   - **The running turn.** The bind lands while the turn that called it is still running, as a
     switch from the model picker can today. The code already handles that case, and the design
     relies on it: the rest of the turn's model requests go to `reply_provider`, pinned when the
     turn began; tool calls stay within the turn's ceiling; a spawn waits for the next turn. Gate
     B's ratchet and the decision-bound slot are the bind's own (`install_bound_provider`). The
     one step that reads the new slot inside the running turn is mid-turn compaction, which would
     summarise with the new model; Gate A has just admitted that model for this chat, so nothing
     crosses a tier. The card's "from your next message" is therefore true for every reply. The
     extension's instructions ask the model to finish its reply after a switch, which keeps the
     compaction case rare.
   - **Side effects the card names.** `update_provider` revokes both the Biorouter Copilot and the
     Biorouter Browser grants, so the card says so for whichever is active. A Crew chat's model is
     fixed (`crew_model_fixed`, and Crew's `check_provider_binding`), and Crew chats never see the
     tools.
   - **DR-26.** The route returns the cross-institution notice after the bind; DR-26 says the
     person must see it before proceeding. The card therefore carries a preview, and the preview
     builds no provider and sends nothing, so drawing a card can never reach a network:
     - The host computes the candidate's tier and institutions from metadata alone, through
       `model_setup::preview_axes(provider, model)`, which calls the same pure predicates the
       providers' own `tier()` and `affiliations()` call (`ucsf_gateway_tier`,
       `self_hosted_tier` and their affiliation twins, `providers/mod.rs`), Ollama's cached
       `MODEL_FACTS` for a cloud tag, and `declared_axes` for a decision provider. A provider
       whose tier needs a request to know (an Ollama model whose facts are not cached) is shown as
       Public on the card, the stricter answer, with "tier confirmed when you switch".
     - It asks the pure `cross_affiliation_warning` (`affiliation.rs:836`) with those axes and the
       chat's connectors, the same composition `ExtensionManager::cross_affiliation_warnings` runs
       inside; PR 3 extracts that inner composition so both call one function.
     - It samples no `CallCapability` and constructs no provider, so it adds no Gate H site and no
       `CallCapability::sample` site. It does not call `resolve_provider_axes`
       (`config_management.rs:1642`), which constructs every configured provider. A census line
       names `preview_axes` as metadata only.
     - `the_preview_axes_match_the_built_instance` builds every catalog provider under a fixture
       config and asserts the preview equals the built instance's `tier()` and `affiliations()`.
     - `switch_chat_card_sends_nothing_before_confirm` runs against a recording server and
       asserts no request arrives before the confirm.
     - The result after the bind carries `cross_affiliation_notice` verbatim, so any difference
       between preview and bind is still shown.
   - **`set_default`.** It changes only what new chats start on. It runs `write_default_provider`,
     the write half of `set_config_provider` extracted in PR 3, and nothing more. It never calls
     `adopt_person_provider_choice`, so it moves neither SD-12's launch pin nor SD-10's served
     standing. There is no `ProvenChoice` type. A census (`only_the_provider_routes_adopt`) counts
     `adopt_person_provider_choice`'s callers: upsert, remove and set_provider, as today.
   - **SD-12's launch pin.** The pin is read only for `NoKeyInstalled` (`new_chat_bind_decision`
     and `RestoreStanding::of` in `routes/agent.rs`); a keyed daemon never reads it, and a keyless
     daemon never offers `models__change`. So a chat's `set_default` on the desktop writes the
     default a new chat binds through the ordinary keyed rule, and the pin, which a keyed daemon
     does not consult, is untouched (`a_card_set_default_leaves_the_launch_pin_alone`).
   - **DR-33.** No action writes a chat's decision models or `public_basis.v1`. A chat's monitors
     remain a person's confirmed save.
4. **Installers.**
   - The daemon names a target from a closed list; the desktop card shows the command main will
     run for that target, read from main's own list, and says it runs on this computer.
   - The button appears only when main started the daemon, so the install and the re-probe are on
     one computer.
   - A test pins main's fallback list to the daemon's spec, so the two agree in a matched build.
   - The vendor installers are not pinned: Anthropic's piped script and `npm install -g
     @openai/codex@latest` install whatever the vendor publishes that day. The card says it
     downloads from the vendor (decision 1).
   - `sudo` never runs from the app.
   - `serve` never runs an installer.
   - A step card read back from a transcript has no button (WI-17).
5. **Downloads.**
   - `POST /ollama/pull` takes only a model Biorouter's catalog names (the recommended Ollama pair
     and the Ollama tags `MODEL_CATALOG` lists), only into an Ollama on this computer, and only
     with the proof of a person. Any other name is refused with "pull it with `ollama pull
     <name>`", as the decision installer does.
   - `download_local` and `install_decision_model` accept the same catalog names, so the chat never
     starts a raw Hugging Face download, although `/llamacpp/ensure` still accepts one (see
     "Follow-ups").
   - From PR 6, every Llama Server file Biorouter downloads (chat and decision) is checked against
     its pinned SHA-256 once after download, and a mismatch is refused, not warned about.
   - A chat model file already on the computer from an earlier release is hashed once in the
     background on the first launch after PR 6. A mismatch there is a warning on its row with
     **Download again**, not a refusal, because the file works today and refusing it would stop a
     person's chats without notice. A decision model has no earlier release, so its files are
     always refused on a mismatch.
   - An Ollama GGUF layer is trusted by its content address: Ollama names each blob by its own
     SHA-256 and checked it on pull, and Biorouter re-hashes the blob once against its file name.
     It is not compared with the Hugging Face pin, which names a different file.
6. **Cost and noise.**
   - Checks run only on a person's click or at the end of a setup.
   - A check is two short requests (three with the image step).
   - There is no periodic re-check.
   - At most one model card is open per chat.
   - A refusal ends the call. There is no retry loop.
7. **Configuration facts in a public chat.**
   - A public chat, and every Claude Code or Codex chat, sees private providers only as catalog
     facts and coarse state (see "Private providers in a public chat"). Addresses, deployments,
     profile names and fix sentences that name hosts stay with the person.
   - This is not PHI, and a public chat with a shell can still read `config.yaml` (DR-14). The
     reduction keeps the tool itself from being the way such details reach a consumer plan.
   - The same `reduce_for` reduces `GET /models/status` and `GET /models/checks/{id}` for an HTTP
     caller without private standing, so a caller holding only the secret does not get the
     details there either. `GET /config` and `POST /config/read` still return every non-secret
     setting to such a caller, as they do today; the reduction is consistency, not a barrier, and
     that residual stays with DR-14 and the 2026-09-29 ruling (see "Follow-ups").
8. **Other doors.**
   - `/agent/call_tool` refuses both `models` tools.
   - The workspace doors refuse to toggle the capability.
   - Subagents, Crew-scoped chats and decision chats never see it.
   - A bridged call runs on Biorouter's side behind the same cards.
9. **A desktop daemon without its key.** `user_proof_available()` is false, so the change tools
   are withheld and the page's proven routes refuse. The startup `ERROR` from SD-12 already
   explains the fault.
10. **Local decision models and images (PR 6).**
    - The decision server listens on loopback only, with its own per-launch key, like the chat
      sidecar; `/health` stays public and nothing else answers without the key.
    - Images in a decision request reach only a model whose caps admit images, which in PR 6 means
      only the local Llama Server models. Every other flavor refuses an image before sending.
    - Images take exactly the gates text takes. `POST /decisions/decide` asks the daemon secret,
      and with a `session_id`, `reach_chat` and then `privacy_allows` (Gate H's downward half), as
      today. An image is caller-supplied data like the state text: it is never read from a chat,
      a file path or a URL, only from data URLs in the request, so it adds no new reader.
    - The decision log stores how many images a request carried and their sizes, never the bytes.
    - The decision instance ignores `LLAMACPP_EXTERNAL_HOST` and `LLAMACPP_EXTRA_ARGS`: it is
      always the bundled server on loopback. So `llamacpp_decision` is always Private with
      `local: true` and no institution, and it gets that answer from new arms in both
      `declared_axes` (`DecisionChatKind::LlamaServer`, an exhaustive match) and `declared_name`
      (the id string). DR-33's fold then counts it as any private decision model.
    - `is_unmetered_decision_provider` gains the id for pricing only: it decides whether a
      decision is billed, and no tier, gate or fold reads it
      (`unmetered_is_not_a_tier_input` pins that).
    - The id is listed everywhere `ollama_decision` is matched as a decision provider, not only
      in a census. A pairing census
      (`every_decision_provider_id_is_matched_where_ollama_decision_is`) fails when a non-test
      file names `ollama_decision` and not `llamacpp_decision`, unless the file is on the census's
      short list of Ollama-only files, each with a reason (the Ollama pull and readiness code, for
      example).

## Local decision models on Llama Server (PR 6)

### What the owner asked

- Clef 27B and Clef-Flash 9B on the bundled Llama Server, like the chat models, with no Ollama
  needed. No Laya (owner, 2026-12-05).
- Image input now: Clef 27B with `mmproj-Clef-Q8_0.gguf`, and Clef-Flash with its projector if
  one is published (owner, 2026-12-05). One is: `mmproj-Clef-Flash-Q8_0.gguf`.
- Both behind the Decision Model API, and shown on the Models page.

The local-decision-models research (its Path B; kept with the campaign's receipts, not in the
repository) is the basis. Its Laya parts are dropped.

### A second Llama Server instance

- `llamacpp_sidecar.rs` replaces the single `static SIDECAR` with a keyed pair, `Chat` and
  `Decision`. Each has its own port (11543 for chat as today, 11544 for decisions, both with the
  existing ephemeral fallback), per-launch key file, pidfile name, switch lock and lease.
  `reap_orphans` finds both pidfile names.
- A decision request never waits on a chat generation, and a chat model switch never stops the
  decision server.
- The decision argv:
  - `-m <verified model file>` and `--mmproj <verified projector file>` when the projector is
    present, with `--offline`, so a launch needs no network;
  - `--alias`, loopback `--host` and `--port`, `--api-key-file`;
  - `--ctx-size W --batch-size W --ubatch-size W`, because a `clef` server needs the whole prompt
    in one micro-batch;
  - `--parallel 1`, `--no-ui`, `--no-slots`;
  - no `--reasoning`, `--spec-type` or KV-cache flags, and no `LLAMACPP_EXTRA_ARGS` passthrough.
- The child's environment is scrubbed exactly as the chat child's is.
- `DecisionCaps` for these models: `context_tokens` W, `max_concurrency` 1 (one server slot;
  requests queue on the lease in-process), `local: true`, and a new `max_images` field.

### The decision catalog and pinned files

`providers/llamacpp.rs` gains `DECISION_MODEL_CATALOG` beside `MODEL_CATALOG`, with the same
fields plus the projector, the window, `--parallel` and timeouts. Values verified on Hugging Face
on 2026-12-05:

| Entry | Repository and commit | Model file | Projector |
|---|---|---|---|
| `clef-27b` (Clef 27B) | `ggml-org/Clef-GGUF` at `415c1d23f2355fb087cfd4cdb2c04ff6422f4970` | `Clef-Q4_K_M.gguf`, 19,540,136,096 bytes, sha256 `06a819954debafc9664ac6bf3898818185d21d7efe36d0f01009d9958bf6e1fd` | `mmproj-Clef-Q8_0.gguf`, 629,247,456 bytes, sha256 `744ad2db24c336fc9120dd5ba06344c0601b9efd365fe96be01ce5c4e6ab64cf` |
| `clef-flash-9b` (Clef-Flash 9B) | `ggml-org/Clef-Flash-GGUF` at `c3d925454595d792d5333da8b35f3c09911f7568` | `Clef-Flash-Q4_K_M.gguf`, 6,732,781,824 bytes, sha256 `eef2968c238a80d49d340430f22410ea3db9934ad1c6fdb233a503cbf9a9b54e` | `mmproj-Clef-Flash-Q8_0.gguf`, 624,229,728 bytes, sha256 `9dd8bc279f57d33b0697d4d0fe900fe751a24c9e3d30ab90969d4714ffc0722d` |

- Window: 16,384 for both, lowered to 8,192 for Clef 27B if L21 finds the compute buffer or the
  latency too high there.
- Timeouts: derived from the prefill rate L21 measures (Qwen3.8 27B prefilled about 197 tokens
  per second on an M4 Max; the service's 10 s default would fail a long state), with a longer
  first call that includes loading.
- The chat path refuses a decision model: `resolve_chat_model_source` refuses the decision
  catalog's names and a raw spec whose GGUF reports `output_modalities: ["decisions"]`, so a
  person cannot bind Clef as a chat model and get a 501 on every turn. The decision catalog
  refuses chat models the same way.

### Verifying downloads

- **Downloading.** The first download asks llama-server for the files by URL, with `-mu` and
  `-mmu` naming `https://huggingface.co/<repo>/resolve/<commit>/<file>`, so the commit is pinned
  in the request itself. Before building, read `common/arg.cpp` at b12977 to confirm where `-mu`
  and `-mmu` store a file and that `--offline` reuses it. If they do not fit, the fallback is `-hf
  <repo> --hf-file <file>` (added by the b12977 branch), which takes the branch tip because `-hf`
  has no revision option; the SHA-256 check below then catches any change.
- **Verifying.** After a download, and whenever a file's size or modification time changes,
  Biorouter hashes the file once and records `(path, size, mtime, sha256, origin)` in
  `<data>/llamacpp/verified.json`, where `origin` is `downloaded` (fetched by Biorouter after PR 6)
  or `found` (a chat model file already on the computer). A later launch trusts the record while
  size and mtime are unchanged, so an 18 GiB file is not re-hashed on every start. A `downloaded`
  file whose hash does not match its pin is refused with a sentence naming the file and
  **Download again**; it is never used.
- **Chat models too, with a migration.** The same record replaces `cached_file_matches`'s
  size-only warning for `qwen3.8-27b` and `gemma4-31b`. A chat model file that was already on the
  computer before PR 6 (it has no record) is used as today while Biorouter hashes it once in the
  background at low priority, and is recorded as `found`. A mismatch on a `found` file is a
  warning on the row ("This file
  does not match the published one") with **Download again**, and the model keeps working; it is
  not refused, because a person's chats would otherwise stop without notice. A file downloaded
  after PR 6 is refused on a mismatch, as decision files are
  (`an_existing_chat_model_file_that_does_not_match_warns_and_keeps_working`).
- **Ollama layers by content address.** An Ollama GGUF layer is not compared with the Hugging
  Face pin: Ollama publishes its own conversion, and its blob is named `sha256-<digest>` by its own
  content, which Ollama checked on pull. Biorouter re-hashes the blob once against the digest in
  its file name and records it like any other file
  (`an_ollama_layer_is_trusted_by_its_content_address`).

### The adapter flavor and the provider id

- `SystemOneFlavor::LlamaServer` in `system_one.rs`: the bearer key from the decision instance's
  key file, no `keep_alive`, and error mapping for llama-server's messages ("input (N tokens) is
  too large to process", `exceed_context_size_error`, 400 for an invalid request, 501 for a model
  that is not a decision model or an image with no projector). It never echoes the body, as the
  other flavors do not. It refuses a one-level `score` before sending, because llama-server takes
  2 to 10 levels.
- The provider id `llamacpp_decision` (`LLAMACPP_DECISION_PROVIDER` in
  `providers/decision/catalog.rs`) is opened by `ConfiguredDecisionModels` through the same
  `SystemOneAdapter`. It is added wherever the code matches `ollama_decision` by name:
  `DECISION_CHAT_PROVIDERS` (which becomes an array of three), a new
  `DecisionChatKind::LlamaServer` with its arm in `declared_axes` (`decision/chat.rs:134`; the
  match stays exhaustive, so a missing arm does not compile), the id's arm in `declared_name`
  (`privacy/decision_axes.rs:674`, a string match, which the pairing census covers),
  `is_unmetered_decision_provider` (pricing only), `model_in_words` and `place`,
  `providers/pricing.rs`, `providers/readiness.rs`, `providers/factory.rs`, `decision/settings.rs`,
  `decision/save.rs`, the CLI's `decide.rs` and TUI, and on the renderer `decisionWire.ts`,
  `decisionWords.ts`, `providerOrdering.ts` and `SwitchModelModal.tsx`. Each of the 37 non-test
  Rust files that name `ollama_decision` gets a look, and the pull request lists the ones that
  needed no change; those become the pairing census's list of Ollama-only files, each with its
  reason.
- The decision instance is always the bundled server on loopback: it ignores
  `LLAMACPP_EXTERNAL_HOST` and `LLAMACPP_EXTRA_ARGS`. So `llamacpp_decision` is always Private
  with `local: true` and no affiliation, from metadata alone
  (`a_decision_chat_on_llamacpp_decision_is_private`).

### Image input

- `DecisionRequest` gains `images: Vec<String>`, data URLs only (`image/png`, `image/jpeg`,
  `image/webp`). Starting limits, to be confirmed in L17: at most 4 images, each at most 4 MiB
  decoded. The field is new, so an older daemon refuses a request that carries it
  (`deny_unknown_fields`), which is the safe failure.
- `DecisionCaps.max_images` is 0 for every model without a projector. The service refuses a
  request with more images than the model admits, before sending, with a sentence.
- The window estimate adds a per-image token cost, measured in L17, so an image never pushes a
  request past the micro-batch.
- `build_state` sends the images as `files` placed before the state, the order llama-server
  expects.
- The decision log records the count and sizes, not the bytes.
- `POST /decisions/decide` takes the field through `DecisionRequest`, and
  `biorouter decide --image <file>` reads a file into a data URL.
- The route's gates are unchanged and apply to images as to text: the daemon secret; with a
  `session_id`, `reach_chat` (the transcript gate's refusal) and the service's `privacy_allows`
  (Gate H's downward half). The daemon never fetches an image: a URL, a file path or anything
  but a data URL is refused, so an image adds no reader of a chat, a file or the network
  (`images_take_the_decide_routes_gates`).
- The `decide` tool and monitors taking images are follow-ups; PR 6 gives the API and the CLI.

### Installing, suitability and the Models page

- `INSTALLABLE_DECISION_MODELS` gains a `runtime` (`ollama` or `llama_server`). The two Clef
  entries are `llama_server`. `POST /decisions/models/install` dispatches by runtime, asks the
  same daemon secret as today, and takes catalog names only. `GET /decisions/models/install`
  reports each entry's runtime, size and, for Llama Server entries, suitability.
- Suitability uses the chat catalog's states (`suitable`, `above_recommendation`,
  `below_minimum`, `cpu_only`, `unknown_resources`), counting the Llama Server chat model when
  one is configured, because the two run together:

  | Model | Minimum | Recommended | CPU-only machines |
  |---|---|---|---|
  | Clef 27B | 32 GiB alone | 64 GiB beside a local chat model | Works, never recommended |
  | Clef-Flash 9B | 16 GiB | 24 GiB | Slow, never recommended |

- `/llamacpp/delete` learns the decision catalog's names, so the row's Delete frees the model and
  its projector. `/llamacpp/status` reports the decision instance's state beside the chat one.
- The Models page's Decision models section shows both entries (Download, suitability, "Reads
  images", Delete), the Monitors dialog's install panel offers them, and `SwitchModelModal` lists
  them as decision models.
- The CLI's `biorouter models decision pull` and `list` learn the entries.

### What PR 6 leaves for later

Path A (Clef 27B through Ollama), the `decide` tool and monitors with images, and Laya are not in
PR 6. "Follow-ups" lists them.

## Tests

Tests are written first and fail on `main` before each pull request's code lands. PR 3's tests
are the exception: it changes no behaviour, so its proof is the privacy suite passing unchanged
before and after, with the census anchors intact.

### Rust unit (core)

- `model_setup::checks`:
  - `a_rejected_key_fails_at_credentials_with_a_fixed_sentence` (mock answers 401 and echoes the
    key);
  - `the_tool_call_step_asks_for_the_tool` (the request names `get_weather` and the fixed prompt);
  - `a_text_answer_to_the_tool_request_is_a_warning` and `a_warning_reads_as_limited`;
  - `results_never_hold_a_config_value` (a seeded secret searched for in every serialized result);
  - `every_provider_config_key_maps_to_its_target` (a table test over every provider's declared
    `ConfigKey`, every destination key and every capability key: a write through the Config
    observer drops exactly the targets that read it), `the_cli_registers_the_observer`, and
    `an_outside_edit_keeps_the_last_result_and_its_age`;
  - `only_listed_writers_call_changed` (the census of explicit `changed()` callers: downloads,
    deletes, decision and speech installs);
  - `a_check_that_started_before_a_change_is_discarded` (the marker is newer than the job's
    start, so the result is not written and the row says to check again), and
    `two_targets_written_at_once_keep_both_results` (one file per target);
  - `check_all_leaves_out_a_busy_or_unloaded_local_model`, and
    `a_rows_check_waits_behind_the_lease`;
  - `at_most_four_targets_run_at_once`;
  - `cancel_marks_unstarted_steps_skipped`;
  - `a_second_request_joins_the_running_job`, and `one_caller_stopping_leaves_the_other_waiting`.
- `model_setup::destinations`:
  - `a_default_address_has_no_warning_line`;
  - `a_non_default_address_gets_the_warning_line`;
  - `a_key_with_no_declared_default_has_no_warning_line` (the answer is `NoDeclaredDefault`,
    never `Default`);
  - `a_custom_provider_naming_another_providers_key_says_so`;
  - `destination_rule_has_one_definition` (`leaves_destination_unchanged` and
    `declared_defaults` live in core and are called by upsert, remove and the card writer);
  - `model_setup::preview_axes`: `the_preview_axes_match_the_built_instance` (every catalog
    provider under a fixture config: the preview equals the built instance's `tier()` and
    `affiliations()`), and `an_uncached_ollama_tag_previews_as_public`.
- `model_setup::credentials`:
  - `undeclared_keys_are_dropped`;
  - `a_capability_key_is_refused`;
  - `program_and_certificate_paths_are_never_card_fields` (`CLAUDE_CODE_COMMAND`,
    `CODEX_COMMAND`, the three certificate paths, `LLAMACPP_EXTRA_ARGS`);
  - `a_provider_request_the_host_did_not_park_is_refused` and
    `a_provider_request_for_another_session_or_provider_is_refused`;
  - `an_extension_install_card_cannot_carry_provider`;
  - `only_park_provider_card_constructs_the_provider_destination` (census);
  - `a_rejected_candidate_saves_nothing_and_keeps_the_card_open`;
  - `an_address_typed_in_the_card_is_the_one_checked` (the mock at the configured address records
    no request; the one at the typed address does);
  - `an_unreachable_address_offers_save_anyway_and_try_again`;
  - `the_result_names_keys_never_values`;
  - `setting_hints_do_not_change_what_is_secret`.
- `model_setup::tool_host` and the extension:
  - `change_is_withheld_without_user_proof`;
  - `tools_are_offered_only_to_user_chats`;
  - `models_tools_are_withheld_in_a_crew_scoped_chat`;
  - `models_is_a_capability` (beside `crew_is_a_capability`);
  - `models_resolves_public`;
  - `models_does_not_count_toward_delegation`;
  - `no_read_action_sends_a_request` (a mock provider host records zero requests across every read
    action);
  - `no_key_is_sent_before_its_card_resolves` (for `check`, `set_default`, `set_worker`,
    `set_crew_task_model` and `switch_chat`, a recording server receives nothing while the card is
    drawn, while it waits, and after a cancel);
  - `switch_chat_card_sends_nothing_before_confirm` (a recording server at the candidate's
    address receives nothing while the card, its tier line and its DR-26 preview are drawn);
  - `a_changed_address_after_the_card_opened_sends_nothing`, and
    `the_confirm_reread_covers_every_destination_key` (a change to each destination key,
    `AWS_PROFILE`, `AWS_REGION`, `base_url`, `api_key_env` or a key name, one at a time, sends
    nothing);
  - `a_card_set_default_leaves_the_launch_pin_alone` (after an approved `set_default`, the pinned
    launch configuration and the served operator standing are unchanged), and
    `only_the_provider_routes_adopt` (the census of `adopt_person_provider_choice`'s callers);
  - `private_rows_are_reduced_for_a_public_capability`, and
    `a_bridged_set_up_provider_result_is_the_reduced_shape` (a call admitted through the tool
    bridge on a Public capability gets the reduced result, an unreachable address worded as "the
    address shown on the card");
  - `the_model_cannot_write_card_text`;
  - `one_card_at_a_time`;
  - `remove_key_names_what_stops_working`;
  - `platform_extension_defaults_match_capabilities` and
    `workspace_is_a_default_on_capability_granting_its_whole_surface` updated to eleven entries;
  - `every_bundled_capability_is_bridged_or_withheld_on_purpose` passes with `models` bridged.
- `agents::agent`:
  - `switch_chat_leaves_the_running_turn_on_its_model` (a scripted provider pair: after the
    switch inside a tool call, the turn's next request goes to the old provider and the next
    turn's to the new);
  - `switch_chat_card_carries_the_cross_affiliation_preview`;
  - `switch_chat_card_names_the_grants_it_ends` (Copilot and the Browser).
- `system` (PR 5): `claude_codex_ollama_have_specs`. A test that reads `dependencyChecker.ts` (as
  `the_desktop_constants_match_these` reads `appFolder.ts`) asserts the install commands match.
- `pending_user_action.rs`: `only_resolve_matching_mints_a_proven_approval` (census), and
  `a_proven_approval_names_the_request_it_answers`.
- `privacy_guard_wiring.rs`: the `BindStanding` constructor census (`from_headers` in the route,
  `from_approved_card` in the models host only), the Gate A anchors, the `build_for_check` row in
  the Gate H census, and the `preview_axes` line saying it builds no provider. There is no new
  `CallCapability::sample` site, and no `ProvenChoice` census, because there is no `ProvenChoice`.
- `routes::agent`: `the_extracted_bind_measures_the_raise_before_the_standing` (on a keyless
  daemon, `raise_baseline` is computed before the standing is consulted, as today).
- PR 6, in `providers::llamacpp` and `providers::decision`:
  - `decision_catalog_shape` (64-hex digests, sizes, commits, unique ids, windows not above the
    GGUF's, projector present);
  - `no_decision_entry_resolves_as_a_chat_model` and the reverse, and
    `a_raw_decision_gguf_is_refused_on_the_chat_path`;
  - `decision_argv_sets_batch_and_ubatch_to_the_window`, `decision_argv_has_no_chat_flags`,
    `decision_argv_names_the_projector_when_present`;
  - `the_two_instances_have_separate_ports_keys_and_pidfiles`,
    `a_chat_model_switch_leaves_the_decision_instance_running`, `orphan_reaping_finds_both`;
  - `a_hash_mismatch_is_refused` and `the_verified_record_skips_rehashing_until_size_or_mtime_change`,
    for a decision file and a newly downloaded chat file;
  - `an_existing_chat_model_file_that_does_not_match_warns_and_keeps_working` (a file with no
    record from before PR 6);
  - `an_ollama_layer_is_trusted_by_its_content_address` (the blob is re-hashed against its own
    file name, never compared with the Hugging Face pin);
  - `images_are_refused_by_a_model_without_a_projector` (Baseten and Ollama flavors refuse before
    sending), `too_many_images_are_refused_before_sending`;
  - `the_decision_log_records_image_counts_not_bytes`;
  - `llamacpp_decision_is_private_in_declared_name` and
    `a_decision_chat_on_llamacpp_decision_is_private` (the `declared_axes` arm, with
    `LLAMACPP_EXTERNAL_HOST` set to a remote address, which the decision instance ignores);
  - `unmetered_is_not_a_tier_input` (flipping `is_unmetered_decision_provider` changes no tier,
    gate or fold answer);
  - `every_decision_provider_id_is_matched_where_ollama_decision_is` (the pairing census, with
    its list of Ollama-only files and reasons);
  - `images_take_the_decide_routes_gates` (in the server suite: an image request naming a private
    chat is refused to an unreachable caller with `reach_chat`'s text, and to a public decision
    model by `privacy_allows`; a URL or file path in `images` is refused).

### Rust integration (server)

- `crates/biorouter-server/tests/models_routes.rs`:
  - status returns names, states and addresses, never a value;
  - a secret-only caller gets private rows reduced from `GET /models/status` and
    `GET /models/checks/{id}`; a caller with the user-action proof gets them whole; a caller
    stating a private `X-Caller-Provider` gets them whole;
  - a proven `POST /models/checks` naming a private target without private standing is refused;
  - an unproven `POST /models/checks` gets 403 with a sentence;
  - a proven one returns a job id;
  - a page-started job is listed in `GET /active_work` only with the proof, and cancels through
    `/models/checks/{id}/cancel`;
  - a chat-started job is listed under its chat and stops with the chat's Stop;
  - results arrive.
- `models_checks_no_user_key.rs`, in its own binary because the digest is a process-global
  `OnceLock`:
  - the served person is admitted on `/models/checks` for a public target once SD-22 lands;
  - on a page whose operator's model is Public, the served person is refused a private target,
    with the sentence that names the app and `biorouter models check`;
  - on a page whose operator's model is Private, the served person may check a private target;
  - a secret-only caller: `POST /models/checks` refused, `GET /models/status` and
    `GET /models/checks/{id}` reduced, `POST /models/checks/{id}/cancel` refused, and the job
    hidden from `GET /active_work`;
  - a desktop daemon that expected a key refuses.
- `models_read_no_user_key.rs`, its own binary for the same reason:
  `models_read_on_a_keyless_daemon_follows_the_chats_tier` (a public chat reads private rows
  reduced whatever the served operator's tier; a private chat reads them whole).
- `models_tools.rs`, a whole chat against a scripted mock model that calls `models__change
  set_up_provider`:
  - a test client answers the card through `/action-required/secrets` with the proof header;
  - a loopback mock provider accepts only the throwaway key;
  - asserts that the config was written, the check ran, and the key appears nowhere in the session
    database or logs.
  - Further cases:
    - `switch_chat` from a private chat to a public model is refused;
    - `switch_chat` with no approval is refused;
    - `/agent/call_tool` refuses both `models` tools;
    - a bridged call's card is withdrawn at the deadline;
    - a rejected key's note in the conversation is the fixed sentence, against an echoing mock.
- `ollama_pull_route.rs` (PR 5): against a mock Ollama that streams `/api/pull` progress; refuses
  an uncatalogued name, a remote Ollama and a request without the proof.
- `crates/biorouter/tests/decision_system_one.rs` (PR 6), extended with a fake System One server
  for the `LlamaServer` flavor: each llama-server error mapped to Biorouter's sentence without
  echoing the body, the 501 for an image with no projector, a one-level score refused before
  sending, images sent as `files` before the state.
- CLI: `crates/biorouter-cli/tests/models_cli.rs`. `biorouter models check` against the mock exits
  1 on a rejected key, its output never contains the key, and it asks y/N before a target with a
  note (a non-default address, or another provider's key) unless `--yes`. `dictation_cli.rs` is
  updated for the renamed strings.

### Vitest

- `AppSidebar.test.tsx`: the Models row, its glyph and its position.
- `ModelsView.test.tsx`:
  - each section renders;
  - every chip state, Limited included;
  - each row's `ProviderLine` shows the address, and the warning line only when it is not the
    default;
  - every `/models/*` request carries `userActionHeaders()`;
  - **Check all** always opens its popover: one checked box per set-up target with its address
    and any warning line, the cost line, Cancel focused; unchecking a target leaves it out of the
    post; a busy or unloaded local model is listed as left out;
  - a row whose line warns expands in place to **Check anyway** and **Cancel**, Cancel focused,
    and posts only after Check anyway; a row without a warning line posts at once;
  - on a browser surface whose operator is Public, a private row shows the app and
    `biorouter models check` line and no Check button;
  - **Stop** cancels every running page job through `/models/checks/{id}/cancel`;
  - a provider modal save ends in a check job for that provider;
  - a `models` change on the catalog feed re-reads without a reload;
  - on a browser surface, install rows show the command and no button.
- `settingsSections` redirect tests: every old deep-link key lands on its `/models` anchor.
- A copy guard: no "Settings > Models" outside the danger zone.
- `SecretRequestCard.test.tsx`: the provider title and `ProviderLine`, the address field
  prefilled and editable with the warning line following edits, the rejected and unreachable
  notes, unmasked setting fields.
- `ModelStepCard.test.tsx` (PR 5): the command shown is `dep:check`'s `installCmd` for the target;
  **Install** calls `installDependency(name)` with that name; sudo shows the terminal option; no
  button with an external backend or an unknown target; a card read back from a transcript draws
  one line and no button; a browser surface shows the command only.
- `codingAgentControls.test.tsx` (PR 5): Install on the not-installed row, PR A's Update on the
  installed row, never both.
- `ModelCheckList.test.tsx`, shared by the readout card and the tool row.
- `ChatInput` key-paste warning: shown for a key shape in the composer and the message editor,
  **Send anyway** sends.
- PR 6: the Decision models rows (Download, suitability, "Reads images", Delete), the install
  panel's Llama Server entries, and the decision model rows in `SwitchModelModal`.

### Browser test of the Models page

`ui/desktop/src/components/models/modelsPage.browser.test.tsx`, in Chromium:

- rows keep their transparent 1px border (fills before lines);
- a chip's readout card previews after 300 ms of hover and pins on click;
- the page has no horizontal overflow at the 721 px window floor and at all three Text sizes;
- the band's actions and the Check all popover stay clear of the 44 px drag band.

### Live test plan

**Setup for the GUI scenarios.** These run without the owner.

- An isolated root: `BIOROUTER_PATH_ROOT` is a new temporary folder and
  `BIOROUTER_DISABLE_KEYRING=true`.
- The dev daemon and dev GUI are launched as `docs/desktop-ui/launching-the-dev-gui.md`
  describes, with `BIOROUTER_NO_HMR=1`.
- The GUI is driven with agent-browser over CDP, in a named session.
- **The mocks.** Loopback servers the harness starts. None is a local model under test; they
  answer with scripted text and tool calls.
  - An OpenAI-style mock implements `/v1/models` and `/v1/chat/completions` (streamed and
    blocking, with a tool call when a tool is offered). It accepts only a throwaway bearer key the
    harness generates at start (`sk-test-` plus random hex). `OPENAI_HOST` points at it, so its
    row carries the warning line. `openai` is Public whatever its host.
  - An Ollama-style mock implements `/api/tags`, `/api/show` (capabilities `completion` and
    `tools`), `/api/chat` (streamed, with a tool call when offered), `/api/ps` and a streamed
    `/api/pull`. `OLLAMA_HOST` points at it. A loopback Ollama is Private (`self_hosted_tier`),
    so a private chat may switch to it.
  - A recording server that logs every request it receives and answers 401.
- **The chat's own model.** A real Versa model, loaded from
  `/Users/wgu/Desktop/BioRouter/live-test.env` (`set -a; source …; set +a`, values never
  printed). It is never a local Llama Server or Ollama model. After its first turn the chat is
  classified Private.
- **After each scenario.** Search for the throwaway key in the isolated root's session database,
  logs and diagnostics bundle, in the renderer console, and in a network capture. Exclude only
  `secrets.yaml` and the one `POST /action-required/secrets` body. Any other hit fails the run.
  This covers the card path only; a key typed into the composer is expected to be in the session
  database.

**Scenarios.**

- **L1. Set up OpenAI from a chat.** The card opens with the mock's address and the warning line;
  the throwaway key is typed into the password box; the row and the tool row reach Works.
- **L2. A wrong key.** The card says rejected with the fixed sentence, stays open, and nothing is
  saved. The mock echoes the key in its 401 body; the key is not in the conversation.
- **L3. Cancel.** The result says cancelled, and nothing is saved.
- **L4. The Models page.** A provider modal save ends in a check job. **Check all** opens its
  popover with one checked box per target, the OpenAI mock with its warning line and the cost
  line; Cancel sends nothing; unchecking one target and pressing Check sends nothing to it. The
  OpenAI row's own Check expands to Check anyway and Cancel first. A readout card pins. **Stop**
  ends a second run. The page updates with no reload when the chat changes a model.
- **L5. Switch the chat.** `switch_chat` from the Versa chat to the Ollama mock's model (Private,
  a sideways move), one reply from it, and `switch_chat` back to Versa. Then `switch_chat` to the
  OpenAI mock: an expected refusal. Gate A refuses with its sentence, the chat stays on Versa, and
  the run passes only if the refusal appears.
- **L6.** `set_default` and `set_worker`, each card showing the address line.
- **L7. Nothing is sent before a person sees where.** The harness writes the recording server's
  address into the isolated `config.yaml` as `ANTHROPIC_HOST`, with a throwaway Anthropic key.
  - CLI half: `biorouter models check` prints the recording server's address and the warning
    line, and the server receives nothing until the harness answers y.
  - Page half: the Anthropic row shows the address and warning line; its own Check asks again
    inline and nothing arrives on Cancel; Check all's popover lists it; nothing arrives until
    **Check** in the popover is pressed.
  - Chat half: every `models__read` action leaves the server's log empty; asking the chat to check
    Anthropic raises a card naming the recording server; nothing arrives while the card waits or
    after Cancel; one request arrives after Allow.
- **L8. `serve`.** Page half, with the operator's model Public: a public row's Check works
  through SD-22, and the Versa row shows the app and `biorouter models check` line with no
  button. Restarted with the operator's model Private: the Versa row checks. Chat half: the chat
  has no change tool, the model points to the page, and `models__read status` in a public chat
  shows Versa reduced.
- **L9. The bridge.** If Claude Code is already installed and signed in on the machine, the same
  card raised from a Claude Code chat through the bridge, and `models__read status` there shows
  Versa's row reduced.
- **L10. Ollama (PR 5).** Against the Ollama mock: install skipped (the mock answers), pull
  progress for a catalog name, a refused uncatalogued name, the check.
- **L11. Navigation (PR 2).** Settings › Models shows the Open Models row and the danger zone;
  every old deep link and the main process's `set-view` land on `/models`; the sidebar row sits
  last in Components.
- **L12. Picker regression (PR 3).** The composer's model picker and Settings' default model
  control switch models exactly as before, including a refused move below a private chat's
  classification and DR-26's notice on a cross-institution switch.
- **L13. Real keys.** `crates/biorouter-server/tests/models_checks_live.rs`, `#[ignore]`:

  ```bash
  set -a; source /Users/wgu/Desktop/BioRouter/live-test.env; set +a
  BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --test models_checks_live -- --ignored --test-threads=1
  ```

  - The test reads keys from environment variables only, writes them into an isolated
    configuration through the core writer, as the card would, and runs the check job for
    `versa_azure`, `versa_bedrock`, and `baseten` (as a chat model and as one decision call).
  - It asserts Built, Credentials and Reply pass, and records the Tool call outcome.
  - A corrupted copy of each key must fail at Credentials with its fix sentence.
  - It searches its own output for the environment values without printing them. No value is
    ever typed into a field.
  - A provider whose variables are absent is skipped with a line saying so. `azure_openai` and
    `aws_bedrock` have no keys in that file, so they are covered by the mocks and unit tests.
- **L14. Installers in a Linux container (PR 5).** Claude Code, Codex and Ollama installed through
  the CLI step card and `biorouter doctor --fix`, then their checks up to Installed.
- **L15. With the owner present (PR 5).** Signing in to Claude Code or Codex in the GUI flow; the
  real installers on the owner's Mac; any run with the keyring enabled (macOS may show a Keychain
  dialog); `azure_openai` and `aws_bedrock` with the owner's own credentials or AWS profile.
- **L16. Raw Clef servers (PR 6).** The b12977 binary on each Clef model with Biorouter's argv: a
  text decision and an image decision through `/v1/systemone`; a 401 without the key; `/health`
  public.
- **L17. Through the API (PR 6).** `POST /decisions/decide` and `biorouter decide --image`
  against each model: a `noul`, a `choice` and a `score` question, one and four images, a state
  over the window (Biorouter's own sentence), too many images (refused before sending), and a cold
  first call within the first-call timeout. Measures the per-image token cost and confirms the
  image limits.
- **L18. Coexistence (PR 6).** Qwen3.8 27B as the chat model and Clef as a monitor in a Versa chat
  that stays Private: the monitor fires at turn boundaries while the chat model answers, read from
  the decision log; resident memory measured; a chat model switch leaves the decision instance
  running; quitting and restarting reaps both children.
- **L19. Install (PR 6).** Clef-Flash from the Models page row and from a
  `models__change install_decision_model` card (once PR 5 has landed; until then the page alone),
  ending in a check with Decide and Image passing.
- **L20. Hash mismatch (PR 6).** A copied model file with one byte changed (same size, new mtime)
  is refused with its sentence for a decision model and for a freshly downloaded `qwen3.8-27b`;
  the same change to a `qwen3.8-27b` file that predates the verified record warns on its row and
  keeps working; Download again restores both.
- **L21. Speed (PR 6).** Clef 27B and Clef-Flash prefill at 1k, 4k and 16k tokens, idle and while
  the chat model generates, to set the timeouts and confirm the window.

L16 to L21 need the b12977 macOS arm64 archive (17 MB) and about 27.5 GB of model and projector
downloads, which wait for the owner's go-ahead. They run with `BIOROUTER_DISABLE_KEYRING=true`.
The Llama Server QA checklist for both chat models runs once on the b12977 branch, not again here.

## Decisions, as taken

The orchestrator applied these on the owner's instruction to proceed on its recommendations.

- **Decision 1: Running vendor installers after a click.** Yes. Biorouter runs the Claude Code,
  Codex and Ollama installers (including Anthropic's piped script and Codex's unpinned
  `@latest`) through the runner that already installs uv, after a click in a card that shows the
  command. Signing in stays the person's own act in a terminal.
- **Decision 2: Where Models sits.** Last in Components, after Applications.
- **Decision 3: Settings › Models after the move.** A slim tab with an Open Models row and the
  danger zone.
- **Decision 4: The served person may start model checks.** Yes, recorded as SD-22. Narrowed in
  revision 4: a private target also needs private standing (SD-10's private operator tier on a
  keyless daemon), so SD-22 grants nothing for private providers that SD-10 does not already grant
  for listings.
- **Decision 5: The served person on the chat's secret card.** No. On `serve` the chat points to
  the page.
- **Decision 6: A card for checks the chat starts.** Yes, except the check that ends a setup card.
- **Decision 7: `models` on by default.** Yes, switchable in Settings › Chat › Capabilities.
- **Decision 8: The key-paste warning.** Warn on a known key shape and offer **Send anyway**.
- **Decision 9: Custom provider create and delete, and raw Hugging Face specs.** Out of scope;
  listed under "Follow-ups", not filed as issues.
- **Decision 10: Addresses set outside Biorouter.** Reversed. No standings, records,
  fingerprints or retyping. Every action that sends a saved key shows the provider, tier,
  institution and address, with a plain warning line when the address is not the default, and
  the agent never sends a key without that card.
- **Decision 11: Private providers in a public chat.** Names, tiers, institutions, needed key
  names and coarse state only.
- **Owner, 2026-12-05: local decision models.** Clef 27B and Clef-Flash 9B only, no Laya, with
  image input now.

Still open, and needed only for live runs: the owner's go-ahead for the PR 6 downloads (about
27.5 GB), and the owner's presence for L15.

## Follow-ups

Listed here, not filed:

- Custom provider create, update and delete ask only the daemon secret, and delete removes a
  saved key. Whether they should ask the proof of a person.
- `POST /llamacpp/ensure` accepts a raw `owner/repo:QUANT` spec from a secret-only caller.
- The `decide` tool and monitors taking images, after PR 6's API.
- Path A: Clef 27B through Ollama (`clef:27b-q4_K_M`) for people who already run Ollama.
- If llama.cpp adds a revision option to `-hf`, use it in place of the URL form.
- The active-work panel in the renderer, which would list model checks beside other work.
- `GET /config` and `POST /config/read` return every non-secret setting, private providers'
  addresses included, to any caller holding the daemon secret. The models routes reduce private
  rows, but these two do not. Whether they should take the same `HttpCaller` standing is a
  separate change with its own callers to audit (the renderer's config reads, the CLI's shared
  daemon client).

## Drift found while verifying

These are differences between CLAUDE.md, revision 2 and the code at d178166e0. The design
depends on none of them, but each is worth correcting where it is touched.

- SD-20 is taken on `main` (the served person's dictation history,
  `docs/deployment/serve-decisions.md:1769`), and SD-21 is claimed by the skill auto-update
  design. This design's record is SD-22.
- `MSG_INSTALL_SHELL` and `MSG_CHANGE_SHELL` live in
  `crates/biorouter-cli/src/commands/dictation.rs:50,52`, not in `routes/dictation.rs` as revision
  2 said.
- `Agent::update_provider` revokes the Biorouter Browser grant as well as Copilot's; revision 2
  named only Copilot.
- `ActiveWorkKind` has a `BackgroundTool` kind (prefix `tooljob`) that revision 2 did not list.
- `PLATFORM_EXTENSIONS` holds ten entries, not nine, so `models` makes eleven.
- `cached_file_matches` uses a Llama Server file whose size does not match its pin, after a
  warning, and never checks the pinned SHA-256. PR 6 fixes it.
- At b12977, `-hf` has no revision option; `-mu` and `-mmu` take URLs.
- Clef-Flash publishes a projector, `mmproj-Clef-Flash-Q8_0.gguf`, which the owner's decision
  allowed for.
- `live_credential_refusal` copies the provider's message into its 422 body. That is fine for the
  modal, which shows it to the person only; it must not be reused for anything stored in a
  conversation.
- There is no active-work panel in the renderer yet, although the active-work routes and their
  proof guard exist.
- The `CallCapability` constructor census lives in `crates/biorouter/tests/privacy_capability.rs`,
  not `privacy_guard_wiring.rs`, which revision 3 named. `privacy_guard_wiring.rs` has no match
  arms naming `ollama_decision`, so revision 3's "the wiring census gains the id in its match arms"
  described arms that do not exist.
- `GET /config` (`config_management.rs:1506`) and `POST /config/read` (1276) already return every
  non-secret setting to a caller holding only the daemon secret; revision 3 treated the models
  routes' details as if they were new exposure.
- The skill auto-update branch (`platform/skill-auto-update`, worktree `wt/skill-auto-update`) has
  committed only `landing/` files so far; the Rust rows in the shared-file table come from its
  design's plan, not from its commits.
- `platform/codex-live-models` (PR A) has a worktree (`wt/codex-models`) at d178166e0 and no
  commit yet; `platform/claude-code-live-models` (PR B) does not exist yet. Their rows below come
  from the coding-agent models design.
- The website's one "Settings › Models" line that revision 3 placed in `landing/` is in
  `docs/website/pages/providers.html:180`; `landing/docs.html:1029` is the copy
  `landing/scripts/assemble-docs.mjs` builds from it, so the source page is edited and the
  assembled page regenerated.
- Resolved since revision 2: the sidebar row is already labelled "Applications";
  `dictionary` is on by default; the delegation exclusion list names `decisions`, `dictionary`
  and `browser` as CLAUDE.md says; `settings/models/DictionarySettingsRows.tsx` exists.

## Review notes

Two reviews read revision 1 against the code, and a third read revision 3. Every high and medium
point is answered below. Revision 3 replaced the answers that relied on address standings with the
card-shows-destination rule (decision 10 reversed); each is marked.

**First review.**

- *High: `models__read models` and **Check all** send saved keys to shell-plantable hosts.*
  Agreed that revision 1's "sends nothing" was false for `models`, which called
  `get_provider_models`. Kept: `models` answers from the shipped catalog with no request.
  *Replaced in revision 3:* the Unconfirmed standing is gone; Check all now lists every target
  whose address is not the default, with its warning line, before sending, and the person may
  proceed.
- *Medium: the card shows the host but never flags a non-default one.* Agreed. *Replaced in
  revision 3:* the card shows the address with a plain warning line when it is not the default,
  using `declared_defaults` as suggested; there is no record or launch half.
- *Medium: `/ollama/pull` takes any name.* Agreed: `/decisions/models/install` really does take
  only catalog names. `/ollama/pull` takes catalog names only, into an Ollama on this computer
  only, and asks the proof. The same premise applies to `/llamacpp/ensure` today; that is a
  follow-up.
- *Medium: mid-turn rebind and the dropped DR-26 notice.* The running turn keeps
  `reply_provider`, pinned at turn start, so the switch applies from the next message; compaction
  is the one exception and is within the tier Gate A admitted. The card carries a DR-26 preview
  and the result carries the bind's notice verbatim. The grants the bind ends are named on the
  card.
- *Medium: Crew-scoped and decision chats, and the privacy class.* Gate B-1 is an allowlist
  applied at listing and dispatch, so a scoped chat never sees `models`; a decision chat takes no
  tools. `models_tools_are_withheld_in_a_crew_scoped_chat` pins it, and the design says why
  `models` resolves Public.
- *Medium: private metadata in public and bridged chats.* Private rows are reduced for a Public
  capability (decision 11).
- *Medium: the card's command can differ from what main runs.* The daemon names only the target;
  the desktop card shows main's own `installCmd` from `dep:check`, says it runs on this computer,
  and shows a button only when main started the daemon.
- *Low: the rejected sentence could echo the key.* The stored note is a fixed sentence plus error
  class, with an echoing-mock test.
- *Low: a key sent anyway persists.* Stated in the safety review, with the live test's assertion
  scoped to the card path.

**Second review.**

- *High: live scenario 5 cannot work.* `openai` is Public whatever its host, and the Versa chat is
  Private after its first turn. L5 switches to a loopback Ollama mock, which is Private, and
  treats the switch to the OpenAI mock as an expected refusal.
- *Medium: "applies from the next message" is probably false.* The premise did not hold:
  `reply_internal` pins `reply_provider` at turn start and each iteration clones it, and the
  comment beside the tool-call sample says a switch "applies at the next turn". Mid-turn
  compaction is the one slot read, now named.
- *Medium: the host shown on the card is shell-steerable.* *Replaced in revision 3:* the card
  shows whatever the configuration says with a warning line when it is not the default, and the
  confirm re-reads it; the owner's 2026-09-29 ruling places local file edits outside the threats.
- *Medium: page and chat set up differently.* The page's modal already ran a candidate check
  before saving and a check after. The page now starts the same check job, uses the same
  candidate function, and offers the same Save anyway or Try again.
- *Medium: PR 3 too large, refactor tied to the feature.* The Gate A and `set_config_provider`
  extractions are their own PR 3 with no behaviour change; the feature is PR 4.
- *Medium: the install direction lands last and depends on decision 1.* Decision 1 is taken (yes).
  PR 5 now also waits for PR A, whose update action it builds on.
- *Medium: a page-started job has no session id, and a new kind may break the renderer.* The rule
  is explicit and tested from both start points. The DTO's `kind` is a plain string, and no
  renderer code reads the active-work routes yet; Stop is the page's button or the chat's Stop.
- *Medium: Warning has no state, and the tool step has no prompt.* Added the Limited state with
  **Details…** and a fixed tool-call prompt. *Replaced in revision 3:* the configuration
  fingerprint is gone; a Biorouter write clears a result, and an outside change is left to Check
  again.
- *Medium: a transcript card's Install button can be pressed later.* Step cards follow
  `CrewStepCard`'s WI-17 rule, live only while the daemon waits.
- *Lows.* `remove_provider_key` names what stops working; an unreachable address offers Save
  anyway or Try again; `apiKeyShape.ts` is marked new; the related links are written for the
  file's home, `docs/providers/model-setup.md`.

**Third review (of revision 3).**

- *High: `set_default` and `ProvenChoice` against SD-12's pin.* Agreed that running the adoption
  from a chat would move the pin and the served standing, which only the person at the provider
  routes may move. `set_default` now runs `write_default_provider` only; `ProvenChoice` is
  dropped; `only_the_provider_routes_adopt` counts `adopt_person_provider_choice`'s three callers;
  `a_card_set_default_leaves_the_launch_pin_alone` pins it.
- *High: the `switch_chat` preview constructs a provider (Gate H) and may send.* Agreed. The
  preview is metadata only (`preview_axes` over the pure host predicates, cached Ollama facts and
  `declared_axes`), samples no `CallCapability`, and builds nothing;
  `the_preview_axes_match_the_built_instance` keeps it honest and
  `switch_chat_card_sends_nothing_before_confirm` runs against a recording server.
- *High: the confirm re-read must compare against the drawn card, and a custom provider's row
  Check needs a warning.* Agreed. The card keeps a snapshot of every destination key, AWS profile
  and region, `base_url`, `api_key_env` and key names, and the confirm compares it
  (`the_confirm_reread_covers_every_destination_key`). A row whose line warns, custom providers
  naming another provider's key included, confirms inline before its Check.
- *High: SD-22's scope against SD-10, with no-user-key tests.* Agreed. SD-22 admits public targets
  on proof; private targets also need private standing, which on a keyless daemon is SD-10's
  operator tier. `models_checks_no_user_key` covers both operator tiers and a secret-only caller.
- *High: `GET /models/status` and `/models/checks/{id}` expose private details to a secret-only
  caller.* Agreed for consistency: both reduce private rows without private standing, through the
  same `reduce_for` the tool host uses. The design states that `GET /config` already returns the
  same settings to such a caller, so this is consistency, not a barrier; that residual is a
  follow-up.
- *High: pull request plan errors.* All four held. PR 3 now branches after PR 1 (both edit
  `routes/config_management.rs`); `extension_manager_extension.rs` is PR A's and
  `platform/follow-ups`' (no models pull request edits it); `platform/claude-code-live-models` is
  named with its files; PR 6's base is `main` after b12977, PR 1 and PR 2 everywhere. Checking the
  in-flight branches also found `fix/crew-multifile-send` editing `docs/crew/command-line.md`,
  which PR 2's copy sweep edits, so the claim that it shares no file was wrong too.
- *High: PR 6 images against the decide route's gates; unmetered and `DECISION_CHAT_PROVIDERS`;
  the wiring census.* Images take the route's existing gates (secret, `reach_chat`,
  `privacy_allows`) and are data URLs only, never fetched. `llamacpp_decision` is listed in
  `DECISION_CHAT_PROVIDERS`, has arms in `declared_axes` (exhaustive) and `declared_name`, and is
  always the loopback instance, so always Private. `is_unmetered_decision_provider` is pinned as
  pricing only. A pairing census replaces the arms revision 3 wrongly placed in
  `privacy_guard_wiring.rs`.
- *Medium: residual "usual" language.* Replaced by `Default | NotDefault | NoDeclaredDefault`; the
  design says plainly that a provider with no declared default gets no warning line.
- *Medium: a bridged chat's reduced result is untested.*
  `a_bridged_set_up_provider_result_is_the_reduced_shape` added.
- *Medium: the stale-result caller list and the `checks.json` race.* The caller list is replaced by
  a Config write observer with a key-to-target table test; results are one file per target with a
  changed-at marker, and a check that started before a change is discarded. Explicit `changed()`
  remains only for downloads and installs, with a census.
- *Medium: Check all's cost, skipping, and a busy local model.* Check all always opens a list with
  checkboxes and a cost line, leaves out a busy or unloaded local model, and a row's Check on a busy
  model waits behind the lease and says so.
- *Medium: the provider destination's keys, and who may mint it.* Only `park_provider_card`
  constructs it, bound to session and provider; `submit_credentials` refuses an unparked one; the
  destination rule is shared with the routes; program and certificate path keys are never card
  fields.
- *Medium: the `BindStanding` constructor's argument, and `raise_baseline`'s order.*
  `from_approved_card` takes a `ProvenApproval` that only `resolve_matching` mints for a proven
  allow of a proof-backed card; an ordering assertion keeps `raise_baseline` first.
- *Medium: copy sweep gates.* PR 2's gates gain the website page and the assembled
  `landing/docs.html` (`assemble-docs.mjs --check`), the Crew manual checker and its mutant suite
  (whose fixture at line 767 quotes the old path), and the copy guard exempts `docs/history/` and
  shipped release notes.
- *Medium: hash migration and Ollama layers.* Files already on the computer warn and keep
  working; new downloads are refused on a mismatch; an Ollama layer is checked against its own
  content address.
- *Medium: `models__read` on a keyless `serve` daemon.* It follows the chat's admitted capability,
  not SD-10's operator standing, which widens HTTP listings for the person at the page only;
  `models_read_on_a_keyless_daemon_follows_the_chats_tier` pins it in its own binary.

## Pull request plan

### Branches and order

There are six pull requests. None stacks on another's branch: each branches from `main` after the
pull requests it depends on have merged, because deleting a merged base branch closes any pull
request stacked on it.

1. **PR 1** `platform/models-checks`, from `main` at d178166e0 (worktree `wt/models-1-checks`).
2. **PR 2** `platform/models-page` and **PR 3** `platform/models-privacy-extract`, each from
   `main` after PR 1 merges, in parallel with each other (worktrees `wt/models-2-page` and
   `wt/models-3-privacy`). PR 3 waits for PR 1 because both edit `routes/config_management.rs`:
   PR 1 moves `declared_defaults` and `leaves_destination_unchanged` into core and the candidate
   check into `model_setup`, and PR 3 extracts `write_default_provider`.
3. **PR 4** `platform/models-chat`, from `main` after PRs 1 to 3 merge (it also edits
   `routes/agent.rs` after PR 3).
5. **PR 5** `platform/models-installs`, from `main` after PR 4 and PR A
   (`platform/codex-live-models`) merge.
6. **PR 6** `platform/local-decision-models`, from `main` after the b12977 pull request
   (`platform/llamacpp-b12977`), PR 1 and PR 2 merge. It needs PR 1's check service and PR 2's
   page for its rows, and adds no rows to Settings › Models. PR 6 is built later, not in this
   workflow.

### PR 1: Model checks: one service, status and check routes, CLI

1. `crates/biorouter/src/model_setup/{mod.rs, status.rs, checks.rs, store.rs, destinations.rs}`:
   the status aggregator, the check runner, the results store and `describe`.
2. Move the candidate check into `model_setup::checks::candidate`, answering `Accepted`,
   `Rejected { class }` or `Unreachable { class }`. `check_provider` in
   `routes/config_management.rs` calls it, keeps its status codes, and adds `unreachable` to its
   200 body. `declared_defaults` and `leaves_destination_unchanged` move into core
   (`model_setup::destinations`); `/config/upsert`, `/config/remove` and
   `destination_change_refusal` call them there, with no change in what they answer.
3. `crates/biorouter/src/config/base.rs`: the Config write observer at `save_values` and
   `write_secret_values`, reporting changed key names only, and its registration at daemon and CLI
   start.
4. `crates/biorouter-mcp/src/active_work.rs`: `ActiveWorkKind::ModelCheck`, and the DTO doc
   comment.
5. `crates/biorouter-server/src/routes/models.rs` adds `GET /models/status`, `POST /models/checks`,
   `GET /models/checks/{id}` and `POST /models/checks/{id}/cancel`, with utoipa annotations.
   Register the routes. Run `just generate-openapi` and `npm run generate-api`.
6. `crates/biorouter/src/catalog.rs`: `CatalogChanged.models`, published by the observer and by
   `model_setup::changed`, which only the local download, delete, install and CLI update paths call
   (with its census). Per-target result files and changed-at markers in `model_setup/store.rs`.
7. `crates/biorouter-cli/src/cli.rs` and `commands/models.rs`: `biorouter models status` and
   `biorouter models check [--yes]`, which asks y/N for any target with a note. The CLI registers
   the observer, so `commands/configure.rs` needs no store call.
8. The routes reduce private rows through `model_setup::reduce_for` with the `HttpCaller`'s
   standing, and refuse a check of a private target without private standing.
9. Docs: SD-22 in `docs/deployment/serve-decisions.md`. This design moves to
   `docs/providers/model-setup.md` (Status: Proposed), listed in `docs/providers/README.md`.
10. Tests: the `model_setup::checks` and `model_setup::destinations` units (the observer table
    test, the `changed()` census, the per-target store, the stale-start discard, Check all's
    left-out rule), `models_routes.rs` (secret-only, proven and stated-private callers),
    `models_checks_no_user_key.rs`, `models_cli.rs`, and the ignored `models_checks_live.rs`.

### PR 2: The Models page

1. `AppSidebar.tsx`, its test, and the app's route table (`App.tsx`): the Models row and
   `/models`.
2. `ui/desktop/src/components/models/`: `ModelsView.tsx`, `ModelCheckList.tsx`,
   `ModelStatusChip.tsx` (on `StatusPill` and the footer card), `ProviderLine.tsx`, the Check all
   popover, `models.css`, and a `ProviderCatalog` page mode.
3. The provider modal: candidate check through the shared function, **Save anyway** and **Try
   again** on an unreachable address, `ProviderLine` under the address field, and a check job after
   a save.
4. `components/settings/models/ModelsSection.tsx`: slim it to the link row and the danger zone.
   `settingsSections.ts` gets deep-link redirects; `main.ts` gets `set-view`;
   `ConfigureProvidersRoute.tsx` gets Back.
5. Copy: every "Settings > Models" (also spelled "Settings › Models" and
   "**Settings** > **Models**") in Rust strings, the interface and docs becomes "Models > …", with
   the guard test. Update `crates/biorouter-cli/src/commands/dictation.rs`,
   `tests/dictation_cli.rs`, the Crew manual (`docs/crew/command-line.md`,
   `docs/crew/agents-and-chat-access.md`), and the CLAUDE.md lines that name the old path. The
   guard and the sweep skip `docs/history/` and `docs/releases/notes/`, which record what shipped.
6. The website: `docs/website/pages/providers.html` (the Default worker model line), then
   `node landing/scripts/assemble-docs.mjs` to regenerate `landing/docs.html`; and
   `landing/app-mockups.js` NAV, with `landing/scripts/check-consistency.mjs` passing.
7. The Crew manual checker's mutant fixture (`scripts/check-crew-manual.test.mjs:767`) quotes a
   "Settings > Models" sentence it swaps into `installation.md`; update it with the sweep so the
   mutant still lands.
8. Tests: vitest, the browser test, and the redirect and copy guards.
9. Docs: `docs/desktop-ui/models-page.md`, listed in `docs/desktop-ui/README.md` and
   `docs/README.md`; `docs/desktop-ui/provider-catalog.md` and `docs/desktop-ui/decision-models.md`
   updated for the new location.

### PR 3: Privacy extractions, with no change in behaviour

This lands before any new caller, so a reviewer can read it as a refactor and nothing else.

1. `routes/agent.rs`: extract Gate A's body from `update_agent_provider` into
   `bind_chat_provider(…, standing: BindStanding)`, with `BindStanding::from_headers` as its only
   constructor for now. The route returns exactly what it returned.
2. `routes/config_management.rs` (after PR 1): extract `write_default_provider`, the write half
   of `set_config_provider` (`BIOROUTER_PROVIDER` and `BIOROUTER_MODEL`), which adopts nothing. The
   route calls it, then `adopt_person_provider_choice` exactly as today. Add
   `only_the_provider_routes_adopt`, the census of `adopt_person_provider_choice`'s callers
   (upsert, remove, set_provider).
3. Extract the inner composition of `ExtensionManager::cross_affiliation_warnings` into a function
   that takes axes and connectors, so PR 4's metadata preview and the manager call one function.
4. The census anchors: the `routes/agent.rs` tests at 5576, 7384, 7394 and 7453, `auth.rs:1353`
   (`is_user_action(` inside the route), `privacy_ar15_is_retired.rs:356` (`TierRaiseNeedsUser`
   and `raise_baseline` from the route on) and `privacy_guard_wiring.rs:2571`. The route keeps its
   header reads, so `is_user_action(` stays where `auth.rs:1353` looks; each other anchor either
   still finds its call or moves to the extracted body with an unchanged count, and the pull
   request description says which, anchor by anchor. Add the `BindStanding` constructor census
   and `the_extracted_bind_measures_the_raise_before_the_standing`.
5. Tests: the whole privacy list in CLAUDE.md (`privacy::` units, the six integration binaries
   across three crates, `knowledge::tier`) passes before and after with the same counts, plus
   `cargo test -p biorouter-server --test new_chat_no_user_key` and
   `--test provider_setup_no_user_key`.

### PR 4: Set up models from a chat

1. Core:
   - `model_setup/tool_host.rs` (trait, actions, `install`/`get`, the read-only host, the public
     reduction);
   - `agents/models_extension.rs` (the client, its instructions, and `subscribe` for progress);
   - `agents/extension.rs` (the registry entry, capability treatment, the count tests);
   - `agents/extension_manager.rs` (the delegation exclusion);
   - `agents/agent.rs` (the bridge policy).
2. Core credentials:
   - `conversation/message.rs`: `SecretDestination::Provider` and the field hint;
   - `extension_install/credentials.rs`: the route to the provider writer;
   - `model_setup/credentials.rs`: `park_provider_card`, its registry, the writer, the candidate
     check, the address field rule and the shared destination rule;
   - `conversation/pending_user_action.rs`: `ProvenApproval`, minted only in `resolve_matching`.
3. Server:
   - `routes/models_tools/mod.rs` (the host, installed in `commands/agent.rs` beside Crew's);
   - `BindStanding::from_approved_card(ProvenApproval)`, called only by the host;
   - the address line, the metadata DR-26 preview (`model_setup::preview_axes`) and the Copilot
     and Browser line on the `switch_chat` card, and the snapshot comparison at confirm;
   - `set_default` through `write_default_provider`, with no adoption;
   - the host's reduction through `model_setup::reduce_for` on every result for a Public
     capability;
   - `routes/agent.rs`: add both `models` tools to `direct_person_tool_refusal`;
   - `routes/action_required.rs`: the `rejected` and `unreachable` statuses.
4. Privacy census entries in `crates/biorouter/tests/privacy_guard_wiring.rs`: `from_approved_card`
   as `BindStanding`'s second constructor, the `build_for_check` row in the Gate H census (from
   PR 1, if PR 1 adds it first), and the `preview_axes` line. No `CallCapability::sample` site is
   added.
5. Interface:
   - `SecretRequestCard.tsx`, with `ProviderLine`;
   - the `ModelCheckList` renderer in the tool row (`ToolCallWithResponse.tsx`);
   - the composer warning (`ChatInput.tsx`, the message editor, and the new
     `utils/apiKeyShape.ts`);
   - the capability row in Settings › Chat › Capabilities.
6. CLI: provider titles, address lines and the fixed sentences in `collect_secrets`; the
   read-only host in the in-process session; `biorouter models setup <provider>`.
7. Docs: `docs/extensions/built-in/models.md` with its row in `docs/extensions/built-in/README.md`,
   and a section "From a chat" in `docs/desktop-ui/models-page.md`.
8. Tests: the core units, `models_tools.rs`, and the vitest files above.

### PR 5: Install and sign in, from the page and the chat

1. `crates/biorouter/src/system.rs`: optional specs for `claude`, `codex` and `ollama`, per-OS
   commands taken from today's install hints, and Ollama's download page on macOS and Windows.
   `discovery::install_hint` reads the spec.
2. `ui/desktop/src/utils/dependencyChecker.ts`: the fallback entries, with the equality test.
3. `biorouter doctor --fix claude|codex|ollama` through the same spec.
4. Step cards: `ActionRequiredData::ModelStep`; the dismiss route in `routes/action_required.rs`;
   `ModelStepCard.tsx` (the command from `dep:check`, the same-computer rule, WI-17);
   `crates/biorouter-cli/src/commands/model_step/`.
5. `codingAgentControls.tsx` and `copy.ts`: **Install** on the not-installed row beside PR A's
   **Update**; the comment at 433-436 and PR A's CLAUDE.md bullet rewritten.
6. After an install, the host calls PR A's catalog invalidation and refresh.
7. `models__change` actions: `install`, `sign_in`, `download_local`, `install_decision_model`,
   `install_speech_model` and `select_speech_model`.
8. `POST /ollama/pull`: generalize `decision::install::pull` with a capability check parameter and
   reuse its `ollama_place` preflight; catalog names only, into an Ollama on this computer only,
   with the proof; move the renderer's `pullOllamaModel` onto the route, so there is one pull path.
9. Docs: `docs/providers/coding-agents/installing-and-signing-in.md` (after PR A and PR B),
   `docs/extensions/built-in/models.md`.
10. Tests: specs equality, `ollama_pull_route.rs`, `ModelStepCard.test.tsx`,
    `codingAgentControls.test.tsx`, the CLI step test.

### PR 6: Local Clef decision models on Llama Server

1. `providers/llamacpp.rs`: `DECISION_MODEL_CATALOG`, the chat-path guard.
2. `providers/llamacpp_sidecar.rs`: the keyed pair, the decision argv, `--mmproj`, the verified-file
   record and the SHA-256 refusal for both kinds, reaping both.
3. `providers/decision/system_one.rs`: `SystemOneFlavor::LlamaServer`, images in `build_state`.
4. `providers/decision/catalog.rs`, `providers/decision/chat.rs` (`DECISION_CHAT_PROVIDERS`,
   `DecisionChatKind::LlamaServer` and its `declared_axes` arm, `is_unmetered_decision_provider`
   for pricing), `decision/types.rs`
   (`DecisionRequest.images`), `decision/model.rs` (`DecisionCaps.max_images`, words and place),
   `privacy/decision_axes.rs`, `providers/pricing.rs`, `providers/readiness.rs`,
   `providers/factory.rs`, `decision/settings.rs`, `decision/save.rs`, the decision log, and the
   other files that match `ollama_decision`.
5. `providers/decision/install.rs`: the `runtime` field and Llama Server installs.
6. `routes/decisions.rs` (install entries, images on decide), `routes/llamacpp.rs` (delete and
   status for the decision instance). Regenerate the OpenAPI spec and client.
7. `model_setup/checks.rs`: the Image step.
8. CLI: `commands/decide.rs` (`--image`), `biorouter models decision pull|list`, the TUI.
9. Renderer: `decisionWire.ts`, `decisionWords.ts`, `providerOrdering.ts`, `SwitchModelModal.tsx`,
   `DecisionModelInstall.tsx`, and the Decision models rows in `components/models/`.
10. Docs: `docs/providers/llama-server/{README,model-catalog,model-catalog-qa-checklist}.md`,
    `docs/agent-loop/decision-models.md`, `docs/desktop-ui/decision-models.md`, and the CLAUDE.md
    Llama Server block (the decision instance and the hash check).
11. Tests: the PR 6 units above (the hash migration, the Ollama content address, the pairing
    census, `unmetered_is_not_a_tier_input`, `a_decision_chat_on_llamacpp_decision_is_private`),
    `images_take_the_decide_routes_gates`, `decision_system_one.rs`, the decision-axes tests,
    vitest, and the ignored live binary for L16 to L21.

### Gates every pull request passes

- `cargo fmt --check` and `./scripts/clippy-lint.sh`.
- The crate tests the pull request touches, with `BIOROUTER_DISABLE_KEYRING=true`.
- For interface changes: `npm run lint:check`, `npm run format:check` and `npm run test:run` in
  `ui/desktop`.
- After any route change: `just generate-openapi && npm run generate-api`, with no diff left over.
- The retired-name guard and `scripts/verify-docs.sh`.
- For any change to `docs/website/` or Crew manual text (PR 2's copy sweep, PR 6's docs):
  `node landing/scripts/assemble-docs.mjs --check`, `node scripts/check-crew-manual.mjs` and
  `node --test scripts/check-crew-manual.test.mjs`.
- An independent review on Sonnet, and a separate review of any security fix made in response.
- The live scenarios the table below names, run before the pull request is marked ready.
- The five required checks: `test (ubuntu-latest)`, `Unit tests (vitest)`, `test (macos-latest)`,
  `test (windows-latest)` and `no-ai-coauthor`.

### Shared files with work in flight

Only files a models pull request and another in-flight branch both touch are listed, and files
two models pull requests both touch. Whoever lands second rebases on `main` and keeps both
changes. Generated files (`ui/desktop/openapi.json`, `ui/desktop/src/api/`) are never merged by
hand: the second branch re-runs the generation.

Where the rows come from, measured against each branch's merge base with `main`:

- `platform/follow-ups` (worktree `wt/plat-followups`): its commits, which include
  `agents/extension_manager_extension.rs` and `extension_install/transaction.rs`.
- `fix/crew-multifile-send`: its commits, which include `docs/crew/command-line.md`.
- `platform/skill-auto-update`: its committed files are `landing/` only so far; its other rows
  come from its design's plan.
- PR A (`platform/codex-live-models`): no commit yet; its rows come from the coding-agent models
  design's file table.
- PR B (`platform/claude-code-live-models`): not created yet. Its files are
  `providers/claude_code.rs`, the new `providers/claude_code/model_list.rs`, its tests and
  fixtures, and the Claude rows of `docs/providers/coding-agents/how-it-works.md`,
  `docs/getting-started/choosing-a-model-provider.md` and `CLAUDE.md`. It touches no `discovery.rs`, `codingAgentControls.tsx` or
  `SwitchModelModal.tsx`; it is created from PR A's head and targets `main`.

| File | Branches | Lands first | Note |
|---|---|---|---|
| `crates/biorouter-server/src/routes/config_management.rs` | PR 1, PR 3 | PR 1 (PR 3 branches after it) | PR 1 moves the candidate check and the destination rule out; PR 3 extracts `write_default_provider` |
| `crates/biorouter-server/src/routes/agent.rs` | PR 3, PR 4 | PR 3 (PR 4 depends on it) | PR 3 extracts Gate A's body; PR 4 adds `from_approved_card` and the `direct_person_tool_refusal` names |
| `crates/biorouter/src/agents/extension_manager.rs` | PR 3, PR 4 | PR 3 (PR 4 depends on it) | PR 3 extracts the cross-affiliation composition; PR 4 adds `models` to the delegation exclusion |
| `crates/biorouter/tests/privacy_guard_wiring.rs` | PR 1, PR 3, PR 4 | In that order | PR 1 adds the `build_for_check` row; PR 3 the `BindStanding` census; PR 4 its second constructor and the `preview_axes` line |
| `crates/biorouter/src/config/base.rs` | PR 1 only | n/a | Listed because the observer sits on the two write choke points every writer passes |
| `crates/biorouter/src/conversation/pending_user_action.rs` | PR 4 only | n/a | `ProvenApproval`; listed because its repo-walk test counts privileged constructors |
| `crates/biorouter/src/agents/extension_manager_extension.rs` | PR A, `platform/follow-ups` | Either | No models pull request edits it: PR 4's delegation exclusion is in `extension_manager.rs`, and the update tool is PR A's |
| `crates/biorouter/src/extension_install/transaction.rs` | `platform/follow-ups`, PR 4 only if `request_credentials` changes signature | `platform/follow-ups` | PR 4 keeps the extension destination type in `extension_install/credentials.rs`; it edits `transaction.rs` only if the call site must change |
| `docs/crew/command-line.md` | PR 2 (copy sweep), `fix/crew-multifile-send` | Either | Different sections (Crew tasks model line versus file sending) |
| `crates/biorouter/src/catalog.rs` | PR 1, skill auto-update | Either | Skill adds two `CatalogEntryChange` variants; PR 1 adds `CatalogChanged.models` |
| `crates/biorouter-cli/src/cli.rs` | PR 1, skill auto-update | Either | `SkillCommand::Update` and the models subcommands are separate enums |
| `docs/deployment/serve-decisions.md` | PR 1, skill auto-update | Skill expected first | SD-21 is the skill record, SD-22 this one; if PR 1 lands first, SD-22 follows SD-20 with a line reserving SD-21 |
| `crates/biorouter-server/src/commands/agent.rs` | PR 4, skill auto-update | Skill | Skill adds a startup schedule; PR 4 installs the models host beside Crew's |
| `crates/biorouter/src/agents/agent.rs` | PR 4, skill auto-update, PR A | Skill and PR A | Each adds a bridge allowlist entry or policy; PR 4 adds the `models` policy |
| `ui/desktop/src/components/ToolCallWithResponse.tsx` | PR 4, skill auto-update | Skill | Skill changes card copy; PR 4 adds the `ModelCheckList` renderer |
| `ui/desktop/src/main.ts` | PR 2, skill auto-update | Either | A menu label and `set-view` are far apart |
| `ui/desktop/openapi.json`, generated client | PR 1, PR 4, PR 6, skill, PR A | Any | Re-run the generation, never merge by hand |
| `CLAUDE.md` | PR 2, PR 5, PR 6, skill, PR A, PR B, b12977 | Any | Different sections; PR B adds one Claude clause to PR A's section, so it follows PR A; PR 5 rewrites PR A's install bullet, so it follows PR A; PR 6 follows b12977 in the Llama Server block |
| `crates/biorouter/src/providers/coding_agent/discovery.rs` | PR 5, PR A | PR A (PR 5 depends on it) | PR 5 changes `install_hint` only |
| `ui/desktop/src/components/onboarding/codingAgentControls.tsx`, `copy.ts` | PR 5, PR A | PR A | Install beside Update |
| `ui/desktop/src/components/settings/models/subcomponents/SwitchModelModal.tsx` | PR 6, PR A | PR A | PR 2 does not edit it |
| `docs/desktop-ui/provider-catalog.md` | PR 2, PR A | Either | PR A adds Update to the AI agents rows; PR 2 changes the location |
| `landing/app-mockups.js` | PR 2, PR A's website follow-up | Either | `NAV` versus the agents mockup |
| `docs/getting-started/choosing-a-model-provider.md` and other docs naming "Settings > Models" | PR 2, PR A, PR B | Either | PR B edits only the Claude Code rows; PR 2 re-runs its copy guard after rebasing |
| `docs/providers/coding-agents/how-it-works.md` | PR A, PR B | PR A, then PR B | No models pull request edits it |
| `docs/providers/coding-agents/installing-and-signing-in.md` | PR A, PR B, PR 5 | PR A, then PR B | PR 5 last |
| `docs/providers/README.md` | PR 1, b12977 | b12977 expected first | PR 1 adds the model-setup row |
| `crates/biorouter/src/providers/llamacpp.rs`, `llamacpp_sidecar.rs`, `docs/providers/llama-server/*` | PR 6, b12977 | b12977 (PR 6 depends on it) | PR 6 builds on `--hf-file` and the new pin |
| `crates/biorouter/src/providers/decision/install.rs` | PR 5, PR 6 | Either | PR 5 generalizes `pull`; PR 6 adds `runtime` |
| `crates/biorouter/src/model_setup/checks.rs` | PR 1, PR 6 | PR 1 (PR 6 depends on it) | PR 6 adds the Image step |
| `ui/desktop/src/components/models/` | PR 2, PR 4, PR 6 | PR 2 | PR 4 and PR 6 add to the page |

### PR plan table

| PR | Branch | Base | Depends on | Files | Gates | Live scenarios |
|---|---|---|---|---|---|---|
| 1 | `platform/models-checks` | `main` at d178166e0 | none | `model_setup/{mod,status,checks,store,destinations}.rs`, `config/base.rs` (the write observer), `active_work.rs`, `routes/models.rs`, `routes/config_management.rs` (candidate, `declared_defaults`, `leaves_destination_unchanged` moved to core), `catalog.rs`, `cli.rs`, `commands/models.rs`, `privacy_guard_wiring.rs` (the `build_for_check` row), OpenAPI and client, SD-22, `docs/providers/model-setup.md` | Common gates; `cargo test -p biorouter --lib model_setup`; `-p biorouter-server --test models_routes --test models_checks_no_user_key`; `-p biorouter-cli --test models_cli` | L7 (CLI half), L13 |
| 2 | `platform/models-page` | `main` after PR 1 | PR 1 | `AppSidebar.tsx`, `App.tsx`, `components/models/*`, `ProviderCatalog` page mode, provider modal, `ModelsSection.tsx`, `settingsSections.ts`, `main.ts`, `ConfigureProvidersRoute.tsx`, the "Settings > Models" copy sweep (incl. `commands/dictation.rs`, `dictation_cli.rs`, the Crew manual, CLAUDE.md), `docs/website/pages/providers.html` and the assembled `landing/docs.html`, `scripts/check-crew-manual.test.mjs`, `landing/app-mockups.js`, `docs/desktop-ui/models-page.md` | Common gates; vitest; `modelsPage.browser.test.tsx`; redirect and copy guards; `landing/scripts/check-consistency.mjs`; `assemble-docs.mjs --check`; `check-crew-manual.mjs` and its mutant suite | L4, L7 (page half), L8 (page half), L11 |
| 3 | `platform/models-privacy-extract` | `main` after PR 1 | PR 1 | `routes/agent.rs` (Gate A's body), `routes/config_management.rs` (`write_default_provider`), `agents/extension_manager.rs` (the cross-affiliation composition), `privacy_guard_wiring.rs`, the four census anchors | Common gates; the privacy suite with unchanged counts; `new_chat_no_user_key`; `provider_setup_no_user_key`; the adopt census and the ordering assertion | L12 |
| 4 | `platform/models-chat` | `main` after PRs 1 to 3 | PRs 1, 2, 3; the skill update and PR A first where files are shared | `model_setup/{tool_host,credentials,preview}.rs`, `agents/{models_extension,extension,extension_manager,agent}.rs`, `message.rs`, `pending_user_action.rs` (`ProvenApproval`), `extension_install/credentials.rs`, `routes/models_tools/`, `commands/agent.rs`, `routes/{agent,action_required}.rs`, `privacy_guard_wiring.rs`, `SecretRequestCard.tsx`, `ToolCallWithResponse.tsx`, `ChatInput.tsx`, `utils/apiKeyShape.ts`, `collect_secrets`, `docs/extensions/built-in/models.md` | Common gates; the core units; `models_tools.rs`; vitest | L1, L2, L3, L5, L6, L7 (chat half), L8 (chat half), L9; L13 again |
| 5 | `platform/models-installs` | `main` after PR 4 and PR A | PR 4, PR A (`platform/codex-live-models`) | `system.rs`, `discovery.rs` (`install_hint`), `dependencyChecker.ts`, `doctor`, `ModelStep`, `routes/action_required.rs`, `ModelStepCard.tsx`, `commands/model_step/`, `codingAgentControls.tsx`, `copy.ts`, the install actions, `POST /ollama/pull`, `providers/decision/install.rs`, `ollamaDetection.ts` | Common gates; specs equality; `ollama_pull_route.rs`; `ModelStepCard.test.tsx`; `codingAgentControls.test.tsx`; the CLI step test | L10, L14, L15 |
| 6 | `platform/local-decision-models` | `main` after b12977, PR 1 and PR 2 | `platform/llamacpp-b12977`, PR 1, PR 2 | `llamacpp.rs`, `llamacpp_sidecar.rs`, `system_one.rs`, decision `catalog`, `chat`, `types`, `model`, `install`, `settings`, `save`, `decision_axes.rs`, the `ollama_decision` match sites, `routes/{decisions,llamacpp}.rs`, `commands/decide.rs`, decision renderer files, `SwitchModelModal.tsx`, `components/models/` rows, Llama Server and decision-model docs, CLAUDE.md | Common gates; `cargo test -p biorouter --lib providers::llamacpp providers::decision`; `--test decision_system_one`; privacy wiring and decision-axes tests; vitest | L16, L17, L18, L19, L20, L21 |

## What PR 1 built

PR 1 is the service under every surface: `crates/biorouter/src/model_setup/` (`mod.rs`,
`checks.rs`, `status.rs`, `store.rs`, `destinations.rs`), the Config write observer in
`config/base.rs`, `ActiveWorkKind::ModelCheck`, the four routes in
`crates/biorouter-server/src/routes/models.rs`, `CatalogChanged.models`, and
`biorouter models status` and `biorouter models check` in
`crates/biorouter-cli/src/commands/model_checks.rs`. Where it differs from the text above:

- **Markers by key name, not by target.** The Config write observer runs inside the
  configuration write with its lock held, so it cannot read the provider registry to map a name
  to its targets. It writes one changed-at marker per key name (`changed/key-*.json`), and
  `model_setup::changed` writes one per target (`changed/target-*.json`). A target's newest change
  is the newest of its own marker and the markers of every name `KeyMap::reads` says it reads,
  computed whenever a result is read or written. The effect is the per-target marker the text
  describes.
- **A row's tier is the provider's declared tier** (`ProviderMetadata.tier`), a type-level claim
  that errs toward Private (a cloud Ollama tag is Public when built but reads Private here). The
  same claim decides who may start a check (`KeyMap::tier`). A speech model, and a provider the
  registry does not know, are held to Private.
- **Ollama has no busy detection.** Check all leaves out a Llama Server model that is not the
  loaded one or that is answering a chat; Ollama's rows are not left out, because Ollama queues
  requests itself.
- **A decision check goes through the decision service**, with its own Gate H site
  (`assert_alt_tier_allowed` in `privacy_allows`), not through `build_for_check`.
- **A speech model's self-test is the engine's own benchmark** (`dictation::service().bench()`),
  run on the installed model.
- **The CLI lives in `commands/model_checks.rs`**, beside `commands/models.rs`, and asks y/N by
  reading one line of standard input, so a script can answer and no answer is no.
- **The CLI's own local model and speech model commands call `model_setup::changed`** as the
  routes do (`biorouter models local pull` and `rm`, `biorouter dictation` install and remove), so
  a result goes stale whichever door changed the files. The census
  `only_listed_writers_call_changed` lists all five files.
- **Check all over HTTP leaves out private rows** for a caller without private standing and
  names them in the response's `left_out`, rather than refusing the request. A reduced row says
  why in `left_out_of_check_all`.
- **No chat starts a check yet.** `CheckJobs::start` takes the chat's session id, which PR 4's
  tools pass; in PR 1 every job names no chat.

## What PR 2 built

PR 2 is the page: `ui/desktop/src/components/models/`, the sidebar row and route, the provider
catalog's `page` mode, the provider dialog's check before a save, Settings' Models tab slimmed to
its link row and danger zone, the redirects, and the copy sweep with its guard
(`modelsCopyGuard.test.ts`). [The Models page](../desktop-ui/models-page.md) describes it. Where it
differs from the text above:

- **One Check per row, and the fix through the chip.** A set-up row has one **Check**; a row that
  is not set up keeps the catalog's Configure. **Fix…**, **Details…** and **Sign in…** are not row
  buttons: the chip's readout card holds the failed or warned step's fix and **Check again**.
- **A check after a save asks nothing more.** The provider dialog shows `ProviderLine` and its
  warning beside the address field the person saved, so the check job the save starts does not
  confirm the address again. A row's own Check still asks when its line warns.
- **Decision model Install… opens the existing install panel in place**, the one the Monitors
  dialog and the model picker mount. Rows for decision models that are not installed (Clef) are
  PR 6.
- **Speech model rows carry their chip and Check** through `SpeechModelSection`'s `rowSlot`, drawn
  only on an installed model with no download running. A model that is not installed shows
  **Install** and no chip, as Check all lists only installed (set-up) speech targets.
- **The page keeps a list of its check jobs.** A row's Check, a Check again or a dialog's save
  during Check all starts a second job beside the first, as the daemon allows; Stop cancels every
  running job, and a row shows the newest job that holds it.
- **The Model setup capability switch** in Settings › Chat › Capabilities came with the
  `models` capability, in PR 4.
- **The Baseten decision key** is pointed at Models › Chat models, where the Baseten provider row
  is, since the Decision models section lists installed models and the key belongs to the
  provider.
- **The copy guard reads the tracked tree with `git grep`** and allows, beside the danger zone and
  the records, the dated release reviews under `docs/releases/`, test fixtures (exported
  transcripts) and this file, which quotes the old place to say what changed.
- **The sweep also covers the arrow spelling, `Settings → Models`**, which the counts above did
  not measure: the website pages, the landing pages (`download.html`, `faq.html`,
  `local-models.html`, `landing-site-content.md`), several provider and security docs and some
  code comments used it. The guard knows it too.

## What PR 4 built

PR 4 is the `models` capability in a chat: `agents/models_extension.rs` (the two tools, their
offer rule and the roster and dispatch filters), `model_setup/tool_host.rs` (the host trait, the
read actions and the read-only host), `model_setup/preview.rs` (the metadata tier preview),
`model_setup/credentials.rs` (`park_provider_card` and the candidate check),
`ProvenApproval` in `pending_user_action.rs`, the server host in
`crates/biorouter-server/src/routes/models_tools/`, the `rejected` and `unreachable` statuses of
`POST /action-required/secrets`, the provider card in `SecretRequestCard.tsx`, the key warning in
the composer and the message editor (`utils/apiKeyShape.ts`), the capability row, the provider
card and the read-only host in the terminal, and `biorouter models setup <provider>`. The user
guide is [Model setup](../extensions/built-in/models.md). Where it differs from the text above:

- **A check waits in the tool call, and its row says what runs.** `check` and the check after
  `set_up_provider` wait up to 180 seconds for the job and return its reduced result. While they
  wait, the tool row's live line names the target and its step ("Checking OpenAI: tool call",
  "Checking 2 of 4: Versa API Azure, reply"), sent as MCP progress notifications on the
  dispatch's own token (`ModelsClient::register_dispatch`, `ToolProgress` in `tool_host.rs`);
  each line's `progress` is a counter with no total, so the newest line wins. The terminal and a
  bridged call have no row and show nothing. A longer job is followed with `models__read`
  `checks` and its `job_id`.
- **The tool row draws the page's list.** `ModelCheckToolSummary.tsx` reads a check's result, or
  the newest progress notification of a running one, into PR 2's `ModelCheckList`; the running
  list rides that notification's `_meta` (`tool_host::CHECK_PROGRESS_META`), and the result names
  each target (`tool_host::job_result`). [The Models page](../desktop-ui/models-page.md#from-a-chat)
  describes it.
- **`models__read models` follows the call's capability.** For a Public capability (a public
  chat, or a bridged call) a private provider's read returns its id, display name and "Open
  Models > Chat models for details", never its default model or its model list
  (`a_public_capability_reads_a_private_providers_models_by_name_only`,
  `a_public_chat_reads_a_private_providers_models_by_name_only`).
- **A model name is one word before any card is built.** `tool_host::card_model_name` refuses an
  empty name, one over 200 characters, and any whitespace, control or invisible formatting
  character, bracket, comma, semicolon or quote, with `NOT_A_MODEL_NAME` and no card. Every
  shipped model id passes. It is a shape rule, not a catalog check: Ollama tags, Hugging Face
  specs and Azure deployments are often absent from a provider's list, and the card shows the
  person the name and its tier before anything is written.
- **Every composer send path asks about a key shape.** Send and Enter, the queue a send joins
  while a turn runs, the steer chord (Cmd/Ctrl+Enter) and an edit to a queued message hold a
  key-shaped message; **Send anyway** repeats the send it held, so a steer stays a steer
  (`ChatInput.keyPasteSteer.test.tsx`).
- **Every card that names a model states that model's tier.** `set_default`, `set_worker`,
  `set_crew_task_model`, `switch_chat` and each target of `check` run `preview_axes` and write
  the model into the provider line ("New chats will start on Ollama gpt-oss:120b-cloud
  (Public)."). An Ollama cloud tag adds "Ollama sends this model to ollama.com, so it is
  public."; a private provider sent to an address that makes it public adds "Its address is not
  the provider's own, so it is public."
- **Stop while a card is open** answers "Nothing was changed: the chat was stopped." (or
  "Nothing was saved: the chat was stopped." for a provider card), withdraws the card and frees
  the chat's one card. A provider card whose address moved while it was open answers the card's
  own sentence to the model.
- **The Copilot and Browser line on the `switch_chat` card is always shown**, worded "if either
  has one", because the host does not read either permission before the card.
- **The `remove_provider_key` card names what stops working** (new chats, the worker model, Crew
  tasks, and chats on the provider) but does not count the chats.
- **The DR-26 preview is read from metadata, and equals the bind.** `preview_axes` builds no
  provider: it resolves the configured address with the function the provider's constructor calls
  and asks the predicate the provider's own `tier()` asks, which
  `the_preview_axes_match_the_built_instance` holds for every provider. So an Ollama moved to
  another loopback port stays Private, a Versa sent elsewhere is Public, and an Ollama model whose
  facts are not cached reads what the bound instance would say (the "tier confirmed when you
  switch" line above is not needed: that instance refuses to send to a model it then learns is
  remote). `ExtensionManager::cross_affiliation_preview` gives the card the warnings the bind
  would give.
- **`set_default` adopts nothing.** It writes through `write_default_provider`; open chats keep
  their model, and no agent is refreshed.
- **`biorouter models setup <provider>`** is `biorouter configure --provider <provider>
  --secret-stdin` followed by `biorouter models check <provider>`. It takes the provider's secret
  settings only; an address is still changed with `biorouter configure`.

## Related documentation

- [The Models page](../desktop-ui/models-page.md)
- [Model setup (built-in capability)](../extensions/built-in/models.md)
- [Provider catalog](../desktop-ui/provider-catalog.md)
- [Decision models (desktop)](../desktop-ui/decision-models.md)
- [Decision models (agent loop)](../agent-loop/decision-models.md)
- [Shared controls](../desktop-ui/shared-controls.md)
- [Providers](README.md)
- [Coding-agent providers](coding-agents/README.md)
- [Llama Server](llama-server/README.md)
- [Llama Server model catalog](llama-server/model-catalog.md)
- [Baseten](baseten.md)
- [Privacy tiers](../security/privacy-tiers.md)
- [Secret storage](../security/secret-storage.md)
- [Serve decisions (SD-1 to SD-22)](../deployment/serve-decisions.md)
- [Command reference](../cli/command-reference.md)
- [Crew account ownership](../crew/design/account-ownership.md)
- [Crew coding-agent parity](../crew/design/coding-agent-parity.md)
- [Subagents](../agent-loop/subagents.md)
- [Workspace control](../agent-loop/workspace-control.md)
- [Dictation](../dictation/README.md)
- [Continuous integration](../testing/continuous-integration.md)
- [Documentation style](../contributing/documentation-style.md)
- [Documentation organization](../organization.md)
