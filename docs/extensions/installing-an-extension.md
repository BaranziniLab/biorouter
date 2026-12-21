# Installing an extension, and where its credentials go

> **What this is.** How a `.brxt` extension gets installed from each of the four surfaces that can do it, and the design of the credential path — why a secret never enters the conversation, and what that costs.
> **Status:** Current.
> **Audience:** contributors, and operators deciding how to configure extensions safely.

Four surfaces install extensions: **Marketplace** on the desktop Extensions page, **Add extension** then **Install from file (.brxt)** beside it, `biorouter extension install` at a terminal, and an agent asked to do it in chat. They are one transaction with four front doors — [`crates/biorouter/src/extension_install/`](../../crates/biorouter/src/extension_install/) — and before that existed they were three implementations that disagreed on the one thing that matters.

---

## What an install actually does

```
download → validate → extract → uv sync --locked → credentials → register → attach
```

Only the fifth step can stop and wait for a person, and every step after a failure has to undo the ones before it. That is why these are one type ([`ExtensionInstallTransaction`](../../crates/biorouter/src/extension_install/transaction.rs)) rather than a sequence a caller composes: without the undo, a machine is left with a half-registered extension, an orphaned `~/.config/biorouter/extensions/<name>/` tree, and a credential in the keychain for something that is not installed.

The states an install can end in are all reportable, to a person and to a model:

| State | Means |
|---|---|
| `attached` | Registered, and live in the chat that asked for it. |
| `installed` | Registered, but not attached — nothing asked, or the hot-load failed and the extension is still correct for the next chat. |
| `needsCredentials` | Required values are missing and this run may not ask. **Nothing was registered.** The key *names* are reported so an operator can configure them and re-run. |
| `cancelled` | A person declined. Nothing was registered. |
| `failed` | Something broke. Everything this run created was undone. |

Rollback is scoped to the run's own work. Before an upgrade writes package files, it keeps a copy of the working tree and restores it if extraction or dependency setup fails. A partial first install is removed. The Python environment is built at the final install path so its absolute launcher paths remain valid. A credential the machine already held is not revoked, because other extensions may share it.

The provenance receipt a marketplace install writes (`extension-provenance.json` in the configuration folder) records the SHA-256 of the archive it installed in its `bundle_sha256` field, as evidence: nothing refuses an install, a launch or an update on it, and its only readers are a [durable job watch](../agent-loop/waiting-on-jobs.md), which counts it in its source's identity, and the [id rename](extension-renames.md) migration, which compares it before it carries a receipt to the new id.

> **A cancelled credential step leaves a claim on disk, and the claim is what makes it findable again.** A first install keeps its extracted tree and built Python environment. An upgrade restores the previous working package while it waits for the missing credentials. In both cases, an [`InstallClaim`](../../crates/biorouter/src/extension_install/claim.rs) in `extension-installs/`, a *sibling* of the extensions directory so a bundle cannot forge one, names the extension, its source, its stable install directory, and which keys are still needed. No values, ever.
>
> A resume reads the source from that durable claim, downloads again when needed, re-extracts and runs dependency setup at the stable install path. Finish a claimed install with `biorouter extension configure <name>`, which prompts with echo off.

### Pinned Python packages

A bundle's `uv.lock` names every Python package the extension installs, each at one version with its hashes. Biorouter holds an installed extension to that lock when it installs or updates it and every time it starts it ([`extension_install/pinning.rs`](../../crates/biorouter/src/extension_install/pinning.rs)):

| When | What runs | What it rules out |
| --- | --- | --- |
| Install and update, bundle ships `uv.lock` | `uv sync --locked` | uv installs what the lock names. A lock that no longer matches the bundle's `pyproject.toml` fails the install, and the previous version is put back, instead of being resolved again. |
| Install and update, bundle ships no `uv.lock` | `uv sync`, and the result says so | The packages are resolved once, at install time, from the version ranges in `pyproject.toml`. The lock that sync writes into the install folder pins every start after it. |
| Background update, bundle ships no `uv.lock`, installed version pinned by its author's lock | Nothing, until a person accepts | The desktop updater holds the release and its notice says why, with one action, **Update anyway**. The daemon refuses such an update unless the request says a person accepted it. |
| Every start | `uv run --frozen --directory <dir> <entry_point>` | A start never resolves packages. Without `--frozen`, `uv run` locks again whenever it judges the lock stale, which reaches the package index each time the extension starts. |
| Start, install folder has no `uv.lock` | Nothing | The extension is not started, and the message says to update or reinstall it to pin its packages again. |
| Start that names a folder in the extensions folder in any other shape | Nothing | The extension is not started, and the message says the command is not the one Biorouter writes and to reinstall the extension. |

The decision whether a bundle ships a lock is read from the checked archive, not from the install folder: extraction writes over the folder, so a `uv.lock` an earlier version left there is not the new bundle's. Every installer reaches the same two choices: the install transaction (`biorouter extension install`, the agent's install tool), the daemon's `/headless/brxt/upload-install` and `/headless/brxt/install` routes that the desktop and the `biorouter serve` browser use, and the desktop updater's `/headless/brxt/upload-update`. An install of a bundle without a lock reports `dependenciesUnpinned: true` (in the install report, the HTTP response and the agent's install result, which also carries the sentence as `dependenciesNotice`), the CLI prints a line about it, the desktop's install notice says it, and the daemon logs a warning. The desktop updater carries the `upload-update` response's `dependenciesUnpinned` to its update notice, which names each such extension ("<name> had no lock file, so its packages were resolved during the update").

#### An update that would unpin a pinned install

The desktop updater runs on its own, at start and from **Check for Extension and Skill Updates**, often with nobody watching. So it never turns an install whose packages are pinned by the `uv.lock` its author shipped into one whose packages are resolved during the update:

- **What counts as pinned.** Every install and update records, in the install folder, whether the bundle it built shipped its own lock: a bundle without one leaves `.biorouter-unpinned` beside the lock `uv sync` wrote, and a bundle with one removes it (`record_installed_lock` in `pinning.rs`). An install folder that holds a `uv.lock` and no such record is pinned. An install made before this record existed has none, so it counts as pinned, and its first update to a bundle without a lock asks rather than assumes. A folder with no `uv.lock` is not pinned (it cannot start until an update or reinstall writes one). The daemon's inventory, `GET /headless/brxt/installed`, reports it per row as `dependenciesPinned`; the updater reads a row that does not say (an older daemon) as pinned.
- **What the updater does.** After the release's digest, archive and manifest checks pass, a release whose bundle ships no `uv.lock` over a pinned install is held: nothing is sent to the daemon and nothing changes. The notice reads "<name> <version> was not updated" with one sentence of why, and stays until it is answered or closed. **Update anyway** sends that same release, checked again by digest, with `acceptUnpinned: true`, and the usual update notice then says its packages were resolved during the update. A held release is offered again at the next check.
- **What the daemon does.** `/headless/brxt/upload-update` refuses an update whose bundle ships no `uv.lock` over a pinned install unless the request carries `acceptUnpinned: true`, before it writes anything. An older updater that never sends it gets the refusal as an update failure, with the sentence "The update was not applied and nothing was changed...".
- **After acceptance.** The install is unpinned, so a later release that still ships no lock updates in the background as before, with the notice saying so. A release that ships its lock pins the install again, and the next one that drops it is held again.

An install the person starts (the desktop's file installer, the marketplace, `biorouter extension install`, the agent's install tool after authorization) is not held: the person is present, and the result says the packages were resolved.

The config entry keeps the shape every install has always written, `uv run --directory <dir> <entry_point>`. `--frozen` is added only to the process Biorouter starts, so the privacy classifier, removal, renames and the settings page read the entry as before, and every extension installed before this change is covered without a migration.

The start rule fails closed for the extensions folder. A `uv` or `uvx` start whose project folder (`--directory` or `--project`, as `--flag <dir>` or `--flag=<dir>`) is inside it is held to the `uv.lock` of the install folder that holds it, however the folder is spelled: a relative path, `.` or `..` segments, a trailing separator, a link named under the extensions folder, or the extensions folder reached through a link. The folder counts when either its written path, made absolute and normalised, or its resolved path is inside. Such a start runs only in the shape `uv run --directory <dir> <entry_point> [arguments]`, where `--project` may stand for `--directory`, `--frozen` may already be among the options and `--` may come before the entry point, with `--frozen` added when it is not already there. Anything else is refused: an unknown uv option can resolve packages at start (`--with`, `--upgrade`) or be refused beside `--frozen` (`--locked`), options before `run` are not read, and `uvx` installs what it runs from the package index. A named folder that does not exist starts as written, and uv reports it. A `uv` project configured by hand with its project folder anywhere else starts exactly as written.

A refused start is that extension's load result, never the chat's: the chat's other extensions still load, the desktop shows the sentence in its load notice and on the Extensions page, and the CLI prints it before continuing without the extension.

Why a bundle without a lock is still installed: some published bundles carry none (BiorOffice's `extension/` as of 2026-11-30), and refusing them would make a marketplace extension impossible to install or update. Making the lock required is one change in `BundleLock::sync_args` once every listed bundle ships one. `--locked` and `--frozen` need uv 0.3 or later; an older uv fails the install with its own message.

### Version floors

An extension can say which Biorouter it needs in three places, and each one stops a different step with the same words: "This extension requires Biorouter X or later. You are running Biorouter Y."

| Where the floor is | Who reads it | What it stops |
| --- | --- | --- |
| `extensions.<id>.min_biorouter` in the BAAM declarations channel (`declarations.json`, built from the row's `min_biorouter` in `landing/catalog/extensions.json`) | `MarketplaceCatalog::resolve_extension_for_install` (`crates/biorouter/src/marketplace.rs`), which reads the floor from the loaded declarations (`marketplace_declarations::min_biorouter`) each time it resolves a row. The agent's install tool resolves the row again after the person approves it, so a floor that appears between the card and the click still refuses the install. | The agent's install, before anything is downloaded. Removal ignores the floor: the agent's uninstall preflight resolves rows with `resolve_extension_for_removal`, so a person can uninstall what an older catalog let them install, and a private row stays refused to a public caller there too. |
| `minimum_biorouter_version` in the bundle's `manifest.json` | `extension_install::brxt::check_host_version`, on every surface | The install or update, after the download and before anything is extracted. |
| `minimum_biorouter_version` in a kit adapter's `adapter.json` (kit 1.2.0; optional since kit 1.2.1, and refused in a release until a released Biorouter sends the host version, kit 1.2.2) | The adapter itself, on every tool call | When the adapter declares it: every tool call whose `_meta` does not carry `biorouter-host-version` at or above the floor. A Biorouter that sends no version is refused, so the check fails closed on every build older than the one that sends it. An adapter that declares no floor runs on any Biorouter. See [the BRXT adapter kit](brxt-adapter-kit.md#tool-shapes). |

The kit writes the adapter's floor into the bundle's manifest and refuses a build whose two values differ, and the catalog row's `min_biorouter` should name the same version. Its release build refuses an adapter that declares a floor until the kit names a released Biorouter that sends `biorouter-host-version` (kit 1.2.2), so a kit-built bundle carries no floor today.

⚠ **`registry.json` never carries the floor.** Registry v2 rows are read with `deny_unknown_fields`, so a published row with `min_biorouter` would be invalid to every released Biorouter, which would then fall back to its last good or embedded catalog and freeze the marketplace. The floor travels in `declarations.json` instead, whose reader ignores a field it does not know (see [the BAAM catalog](baam-catalog.md)), and the website's catalog check refuses the key on a registry row (rule `registry-keys`). The desktop's own marketplace download (`/headless/registry/download` in `routes/shell.rs`) does not read the declared floor yet, so on the desktop the manifest floor is the one that stops such an install.

### The archive entry rule

Every installer that extracts a `.brxt` applies one rule to the archive before it reads or writes any entry, and refuses the whole bundle when the archive breaks it. The rule and its cases are stated once, in [`crates/biorouter/src/extension_install/archive_entry_cases.json`](../../crates/biorouter/src/extension_install/archive_entry_cases.json). It has two implementations, `check_layout` and `check_entry_names` in [`extension_install/archive.rs`](../../crates/biorouter/src/extension_install/archive.rs), and `checkZipLayout` and `checkZipEntryNames` in [`ui/desktop/src/utils/safeZip.ts`](../../ui/desktop/src/utils/safeZip.ts). Both readers parse the archive themselves from its bytes, by the same steps, rather than trusting a zip library to say where the entries are, and both test suites read the one table and pin its number of cases and archives, so a case the two answer differently fails CI.

**The layout comes first.** Local records start at byte zero and fill the space up to the central directory. Each file has its own uninterrupted record. Its name, version, flags, time, compression method, sizes and checksum match its central header. Streaming writers can leave zero sizes and checksums in the local header and supply them in a matching data descriptor, with or without its signature. Extra field records must fit inside each header and may carry neither ZIP64 metadata nor an alternate Unicode path. The central directory accounts for every entry and ends at the end record on the same disk. The end record and its declared comment consume the rest of the file.

The installer accepts up to 8,192 entries and 16,384 distinct filesystem paths, counting implicit parent folders. Each distinct folder uses 4 KiB of the 256 MiB extraction budget. An explicit entry for a parent already seen counts that folder once.

**Then every entry's name.** A bundle is refused when a name is longer than 1024 bytes (checked first, so a hostile name's length never drives the work of a later check), is not UTF-8, is empty, or holds a NUL, a control character, a character outside ASCII, a backslash or a colon (a drive letter, or a Windows file stream); when it starts with `/`; when a segment is empty, `.` or `..`, ends in a dot or a space, is a Windows device name (`con`, `nul`, `com1` and the rest), has the shape of an 8.3 short name (`MANIFE~1.JSO`) or is longer than 255 bytes; when the archive records the entry as a symbolic link, a device, a pipe or a socket (read from the Unix mode an archive made on Unix or on macOS stores); or when two entries name one path on a case-insensitive disk (by ASCII case, so `MANIFEST.JSON` is `manifest.json`), including one folder spelled two ways.

Names are ASCII because case folding outside ASCII is not one table: disks, Unicode versions and the runtimes that implement them disagree. The daemon's Rust (Unicode 17), the toolchain's Node 24 (Unicode 16) and the desktop's Electron 39 (Node 22, Unicode 15.1) each folded letters the others did not, so a pair the daemon refused as one file the desktop accepted as two, and `ẞ` beside `ss` passed both rules while APFS stores them as one file. An ASCII name folds by one fixed table everywhere. Real extension bundles hold ASCII names.

**Then the reader.** It accepts stored and deflated entries. It measures their expanded bytes against the remaining budget and verifies each size and CRC-32. A deflated stream must consume exactly its recorded compressed bytes. A folder must expand to zero bytes. The Rust installer uses the zlib-rs backend to match the desktop's zlib handling of incomplete streams.

The installer validates from the same parsed map it writes: the archive is read once with every entry's bytes, and the manifest is taken from that map. The extraction then writes that map without ever writing through what the install folder already holds:

1. Before anything is written, every entry's target is resolved. An existing link inside the install folder (an earlier install's, or one made by hand) is followed only while it stays inside, and one that leaves it or cannot be resolved refuses the bundle. Two entries that reach one path through such a link (`alias.txt` linked to `manifest.json`), and an entry that reaches what the disk holds as the other kind (a file where a folder is), refuse the bundle with nothing written.
2. Each file is written as a new file: an existing file at its target is removed first, so an existing hard link (to a file inside the folder or outside it) is replaced and never written through. A target that is a file this extraction already wrote (a disk that folds names the rule does not model) is refused before it is touched.
3. Every file is read back and compared with its entry.

A refusal at step 2 or 3, and a write the disk refuses after the rule passed (a path longer than the disk holds), can leave part of the bundle written, so no installer extracts in place without an undo: the install folder is copied aside first and put back, or a folder the install created is removed, when extraction, the read-back or `uv sync` fails. The install transaction keeps its own copy of that undo across credentials and the config write; the other surfaces use `CheckedArchive::install_into` (`archive.rs`) or `installCheckedZip` (`safeZip.ts`), which are the same procedure. The surfaces:

| Installer | Where |
| --- | --- |
| The install transaction (`biorouter extension install`, the daemon, the agent's install tool) | `BrxtBundle::open` and `BrxtBundle::extract_to`, over `CheckedArchive` |
| The `biorouter serve` browser install | `/headless/brxt/validate` and `/headless/brxt/install` (`routes/shell.rs`), over `CheckedArchive` and `install_into`. The install reads the bundle again, validates it from the map it writes, refuses a manifest that does not install under the name the request gives, and returns the manifest it checked, which the page writes the config entry from. |
| The desktop's Install from file | `brxt:validate-and-read` and `brxt:install` (`main.ts`), over `readCheckedZipFile` and `installCheckedZip`, with the same check of the name, and the same manifest returned for the config entry |
| The desktop's extension updater | `extensionUpdater.ts`, over `readCheckedZip`, with its own copy of the undo |

An exported application's archive (`utils/appExport.ts`) is not an extension bundle and keeps its own path guard, `safeZipEntryTarget`.

### The icon

An extension's icon is the `icon.svg` at the top of the `.brxt`, beside `manifest.json`. It is unpacked with the rest of the bundle, and the app reads it from the install folder. The manifest's own `icon` key is never read.

When the extension will show the plain mark, the daemon's install answer (`/headless/brxt/install` and `/headless/brxt/upload-install`) carries one sentence as `iconNote` (`extension_install::icon`). With no file it says "This extension has no icon yet, so it shows a plain one." With a file that was refused, named almost but not exactly `icon.svg`, or not a plain file, it says "Its icon was not used. Run biorouter icon check to see why." An extension installed from BAAM whose marketplace icon is drawn in its place gets no note about a missing file. The install notice shows the sentence, on the desktop and in a `biorouter serve` page; `biorouter extension install` and the chat's install tool do not report it. Where the file goes and the rules it must pass are in [Package icons](package-icons.md).

---

## The credential path

**A credential goes from the trusted surface to the OS credential store, and nothing else ever sees it.** Not the model, not the provider, not a session row, not a log line, not a process argument, not a diagnostics bundle.

```
 install ──park(Secrets{keys, destination})──▶ card in the chat   (KEY NAMES ONLY)
                                                   │
        user types into Biorouter's own dialog ────┘
                                                   │
        POST /action-required/secrets  (X-User-Action)
                                                   ▼
                                          store the values
                                            ├─ declared secret → OS credential store
                                            ├─ ordinary setting → config.yaml
                                            └─ release the install with the NAMES
 install ◀──── configuredKeys: ["MY_SERVICE_TOKEN"] ────────┘
```

### Why the obvious implementation is wrong

BioRouter already had a mechanism for asking the user something mid-turn: MCP elicitation. Reusing it and giving the form `type="password"` inputs looks like a two-line change, and it fails on its first turn — invisibly.

`createElicitationResponseMessage` builds an `elicitationResponse` whose `user_data` is marked `agentVisible: true`, and `Agent::reply` forwards that whole object to the waiting request. Masking the characters would hide the secret from **the person typing it** and from nobody else: it would still be serialised into the transcript, persisted to the session row, replayed into the next prompt, and flattened into a child agent's transcript.

So the values do not travel on the conversation transport at all. [`SecretRequestCard`](../../ui/desktop/src/components/SecretRequestCard.tsx) takes no `append` and no `onSubmit` — it cannot put anything into the conversation even if it tried — and there is deliberately **no** `SecretResponse` sibling to `ElicitationResponse` for one to be serialised into.

### The guarantee is enforced, not documented

- `UserActionOutcome::SecretsConfigured` has no field a value can sit in.
- `PendingUserActions::resolve` **refuses** a value-bearing answer to a credential card and leaves the caller parked, so the property holds for surfaces that module has never heard of.
- The card carries `{key, label, description, required}` and no `secret` flag — it is the *ask*, and widening it would be one more place a value could be attached. The writer tells a credential from a setting using the manifest's declaration, registered beside the park.
- A key the card never asked for is **dropped**, not written. A form post does not get to choose what lands in the keychain.
- `SubmitSecretsRequest` hand-writes `Debug` to print key names, because a derive would put a passcode into any tracing line or test failure that formatted the body.

### Proof of user

`POST /action-required/secrets` requires DR-16's `X-User-Action` header. The model reaches the same daemon over the same HTTP with the same secret key; without the proof it could satisfy its own credential card with a value it invented and drive the install past the one step that exists to involve a person.

Two consequences worth knowing:

- **The refusal is written for a model to read.** It forecloses a retry and never suggests asking for the value in chat, because that is the exact failure this feature exists to end.
- **A daemon started without a user-action key cannot accept credentials over HTTP.** That includes `biorouter serve` (browser access), which spawns its daemon with `Stdio::null()` on purpose — see [SD-1](../deployment/serve-decisions.md). Configure those at a terminal with `biorouter extension install` or `biorouter extension configure`, which prompt with echo off.

---

## Per-surface behaviour

### Desktop marketplace

On **Extensions**, find the item under **Marketplace**, open its details and choose **Install**. Check the privacy tier and configuration requirements. A conflicting configuration needs review first. The installer downloads the bundle, reports any failure and offers a retry. Keep the file picker off this path. If the manifest requires values, complete configuration before the extension can run.

### Desktop: Install from file (local `.brxt`)

Choose **Extensions → Add extension → Install from file (.brxt)**. This path keeps drag and drop and the file picker, including after a bundle is loaded, so a mis-picked file can be replaced. A path preloaded over IPC (double-clicking a `.brxt` in Finder) is still this route — a preloaded path means "a file is chosen", never "this came from the marketplace".

### CLI

```bash
biorouter extension install ./my-service-1.0.0.brxt
```

At a terminal, missing values are prompted for with **echo off** for anything the manifest declares secret. Unattended, the install stops with a non-zero exit naming the keys it needs and registers nothing.

> ⚠ **This used to warn and register anyway.** A human reading the warning scroll past might catch it; an agent reads the exit code, reports success, and leaves an extension that starts and cannot authenticate. There is no install-it-broken path any more.

For unattended runs:

```bash
printf '%s\n' 'MY_SERVICE_TOKEN=…' | biorouter extension install ./my-service-1.0.0.brxt --secret-stdin
```

`--secret KEY=VALUE` still works and now says out loud that the value is in your shell history and visible to `ps`. Do not put a credential in a command-line argument.

To re-enter credentials later without reinstalling:

```bash
biorouter extension configure my-service
```

Already-configured keys are listed **by name** and never read back to pre-fill a field — reading one back would put it on screen, which is the one thing an echo-off prompt exists to prevent.

### From a chat

The agent calls `install_extension` with an exact trusted BAAM registry id.
BioRouter resolves the download URL itself, validates the model's eligibility and
usually asks for approval of that exact package descriptor. It never accepts an
agent-supplied download URL or shells out to install. Credentials are entered in
BioRouter's own dialog; the agent receives key names and status, never values.

In an eligible desktop chat in **Completely Autonomous** mode, send a single
plain-text request such as `Install biorouter-biomcp from BAAM` or
`Install BAAM extension biorouter-biomcp`. Name BAAM and use the exact registry ID. The request can authorize a first install of a public,
first-party package whose live BAAM listing matches the listing bundled with
Biorouter and whose archive matches the built-in checksum. This installs the
extension disabled and leaves optional settings unset. Update, replacement,
enablement, credential setup and releases without a matching checksum follow
the usual approval flow. The request covers one matching install during that
reply.

A public-model chat cannot install a private connector through this tool: it is
refused before approval or download, independently of the diagnostic privacy
toggle. Attach performs its own reach checks as well. For otherwise authorized
installs, an attach failure is reported separately from installation; an
installed-only result is not evidence that the extension's tools are callable.

### Retrying a failed install in the same chat

When an install from a chat fails after Biorouter has downloaded and read the
extension's archive, the chat remembers that archive's SHA-256. This happens only
in a chat you started yourself; a subagent's chat never remembers one. The next
time the agent tries the same install in that chat, its approval card shows what
the retry is bound to: the operation (install, or install and attach to this
chat), the extensions folder it installs into, the registry id, version, download
address and archive name, the SHA-256 the last attempt read, and what is installed
now. That card, and only that card, offers **Allow for this session**.

**Allow for this session** lets later retries of exactly this install in this
chat go ahead without a card, while they read the same archive. It covers nothing
else: not another chat, not another extension or version, not the other operation,
not another extensions folder, and not different bytes at the same address. Your
answer on the card also lets the attempt in front of you go ahead as any approved
install does, so if that download turns out to hold different bytes, they are
installed and the grant ends with them.

A covered retry skips its card only where the agent would otherwise show the
ordinary approval card and nothing else asks. A rule to always confirm the tool,
your organization's managed policy or a security finding still asks, and so does
a retry in Completely Autonomous mode, which shows the card with the remembered
SHA-256. When the agent makes two calls for the same install in one reply, only
the first goes ahead without a card.

The grant, and the remembered archive with it, ends when:

- the install succeeds, whether or not it was attached to the chat;
- the install stops because a required setting is missing, including when you
  cancel the card that asks for it;
- a retry reads different bytes, in which case a retry that showed no card asks
  on the ordinary install card before it installs anything;
- you press Stop in the chat;
- you delete the chat;
- you restart the app, because the grant is held in memory only and never saved
  with your permission settings.

A retry is covered only while the extensions folder and what is installed for
the extension are still what the card showed. When either differs, a retry that
would have gone ahead without a card asks on the ordinary install card instead,
and a change while a covered retry runs ends the grant.

If the grant ends while a covered retry is still downloading and its turn goes
on, the retry asks on the ordinary install card before it writes anything. A
retry that had already read its archive when the grant ended finishes.

---

## Updating an installed extension

On Extensions, expand **Local** under **Yours** or use search to find the bundle. Use **Update** for an eligible release, or **Review update…** when the update needs a separate decision. The counted bulk action covers eligible extensions. The selected skill check is a separate operation documented in [Skill updates](skill-updates.md).

The desktop app checks installed extensions for a newer release in the background, and since the release that renamed `gptragent` to `gptr` it no longer takes the first `.brxt` of a repository's latest release. An extension BAAM lists follows its registry row (the row's version, its download URL and that asset's SHA-256 digest from GitHub's release API, so a prerelease that is never latest is reachable); any other extension takes only the asset named exactly `<its id>.brxt` from `releases/latest`. A bundle is applied only when its digest matches, its manifest name is one of the installed extension's ids, its entry point is the installed one and its version is the release's; the whole archive is checked by [the archive entry rule](#the-archive-entry-rule) before the install is touched, the manifest is read from the same map that is extracted, the extraction follows the rule's three steps (nothing written when two entries reach one file, never through an existing file), every extracted file must be the bytes that were checked, a download over 256 MiB is refused, and a refused or failed update restores the previous copy. Every install surface also applies Biorouter's extension rename map, so `gptragent.brxt` installs as `gptr` and keeps its own entry point. Why the rules are these, and how the rename reaches saved chats and permissions: [Extension id renames](extension-renames.md).

---

## Staying current: `CatalogChanged` (issue #112)

An install that succeeds on disk is useless if nothing notices. Four inventories read the extension map — `ConfigContext.extensionsList` in the renderer, the Settings list, the composer's picker, and the running agent's `ExtensionManager` — and each used to be repaired by whichever code path happened to write. An install from *outside* the GUI repaired none of them, which is why two correctly installed extensions could not be attached to the chat that had just asked for them.

There is now one event, and every inventory invalidates from it.

```
  set_extension / remove_extension / set_extension_enabled   (this process)
  config.yaml changed underneath us                          (any process)
                         │
             CatalogEvents::global().publish(..)  → revision += 1
                         │
        GET /catalog/changes?since=N   (long poll, parks ~25s)
                         │
       ConfigContext ──┬── Settings list
                       ├── composer picker
                       └── window `catalog:changed`  → non-React consumers
```

### What is in it

`CatalogChanged` carries a monotonic `revision`, a `reason`, and per-extension rows keyed by `name_to_key(name)` — the join every surface already uses, and the only identifier that survives a display-name change. A row carries the normalized `config` so a consumer can repair its row without a refetch, `enabled`, and `bundledSkillIds`: the skills that extension's bundle contains.

> ⚠ **The revision is the contract, not the payload.** A consumer that applies `changes` and never refetches drifts the first time two changes race. `truncated` means the client fell further behind than the daemon's buffer holds, and it is an order to refetch, not a warning: applying a partial history and believing yourself current is the same stale-inventory bug one layer down.

### Three things worth knowing

- **The watcher is what makes a CLI install visible.** `biorouter extension install` in another terminal writes `config.yaml` from a different process and reaches none of the in-process choke points. `spawn_config_watcher` stats the file every two seconds and reports only what this process did *not* do — a plain `stat`, not a filesystem-notification API, because it behaves identically on every platform and over the network mounts a shared config directory sometimes lives on.
- **An identical rewrite publishes nothing.** `syncBundledExtensions` and the capability migrations re-save entries at every startup; announcing those would have every client refetch its whole inventory on every launch.
- **A daemon restart needs no special case.** The revision resets to 0, so a client holding a higher number sees a *lower* one come back and refetches.

### Offered, not attached

A running chat snapshots the extensions it started with. When an extension appears from somewhere else — another terminal, another window — the row appears in the composer's picker and a toast says so, and the click is the user's. An agent asked to install one *in* a chat attaches it itself, because there the user did ask.

`bundledSkillIds` states what the bundle **contains**, not what has been installed to the skills directory — the Rust install path does not install bundled skills today (the Electron one does). Treat it as "look here", never as "these are present".

## Tests

```bash
cargo test -p biorouter --lib -- extension_install
cargo test -p biorouter --test extension_install_secrets
cargo test -p biorouter --test extension_install_boundary_controls
cargo test -p biorouter-server --lib -- routes::shell
cd ui/desktop && npx vitest run src/utils/safeZip.rule.test.ts src/utils/safeZip.test.ts src/utils/safeZip.symlinkBoundary.test.ts
cargo test -p biorouter --lib -- catalog::
cargo test -p biorouter --test catalog_inventory
cargo test -p biorouter-server --lib -- routes::catalog
cd ui/desktop && npx vitest run src/utils/catalogSubscription.test.ts
cargo test -p biorouter-server --lib -- routes::action_required
cargo test -p biorouter-cli --lib -- commands::extension
cd ui/desktop && npx vitest run src/components/SecretRequestCard.test.tsx
```

`extension_install_secrets` is the one that matters, and every test in it asserts an **absence**. That is the point: an implementation that renders the dialog perfectly, stores the value correctly and *also* writes it into `config.yaml` would pass every functional test this feature could have. The surfaces it checks are the plaintext config entry, the published card, the parked call's outcome and its `Debug` rendering, a diagnostics bundle, the session store (the card is ephemeral, so it is never written), and the widest outbound provider payload there is — the coding-agent transcript flattener.

The desktop suite adds a structural assertion for the same reason: `types/message.ts` must define no `createSecretResponseMessage`, because that one line beside `createElicitationResponseMessage` would look like the obvious next step and would put the credential straight back on the transport.

## Related documentation

- [Extensions, skills, and MCP agents](extensions-and-skills-guide.md) — the end-user guide to all three extension kinds.
- [Extension Manager](built-in/extension-manager.md) — the built-in that hosts `install_extension`.
- [Extension id renames](extension-renames.md): the rename map, and the updater's rules for which release it applies.
- [Package icons](package-icons.md): where an extension's `icon.svg` goes and the rules it must pass.
- [Secret storage](../security/secret-storage.md) — where a credential actually lives once stored.
- [Privacy tiers](../security/privacy-tiers.md) — Gate F1, and why it lands on the attach.
- [Browser access decisions](../deployment/serve-decisions.md) — SD-1, and why a browser daemon cannot accept credentials over HTTP.
