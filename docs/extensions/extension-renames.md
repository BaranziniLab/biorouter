# Extension id renames

> **What this is.** How Biorouter gives an extension a new id while earlier versions keep reading the old one: the rename map, what resolves when a name is read, the installers, the updater rules, BAAM's switch to the new ids and the gptr turn-on.
> **Status:** Current. The first migration was `gptragent` to `gptr`. This page uses R for the first app release carrying a given rename. Since the first release after 1.94.7, BAAM lists renamed extensions under their current IDs and still serves the pinned legacy bundles (see [The BAAM switch](#the-baam-switch)), except gptr, whose own `gptr.brxt` BAAM installs from gptr's `v1.5.0` release (see [The gptr turn-on](#the-gptr-turn-on)).
> **Audience:** developers working on extensions, the BAAM catalog or the extension updater, and reviewers of a rename.

The current runtime uses the new tool prefix. Shared configuration and saved chats keep an identity that earlier Biorouter versions can read.

An extension’s id identifies its tools, configuration and provenance. A physical package directory and a custom configuration key can use an earlier spelling. Saved chats, workflows, recipes, subagent lists, transcripts, skills, permissions, hooks and managed policy also refer to extension and tool names.

## The rename map

[`crates/biorouter/src/config/extension_renames.json`](../../crates/biorouter/src/config/extension_renames.json) is the one table, `{"version": 1, "renames": [{"from", "to", "note"}]}`. Each row can also specify `previous_ids` for additional historical spellings of the same extension. All IDs are stable keys (lowercase letters, digits, `_` and `-`) and each occurs in one family. Every historical spelling resolves directly to the current ID. A row is never removed, because an old transcript, workflow or permission names the old id for as long as it exists.

The map lists every old and current id. For example, `gptragent` resolves to `gptr`, whose current tool names include `gptr__sessions`, `gptr__inspect` and `gptr__r`.

Four readers use the file, and only the first reads it compiled in:

| Reader | What it does with the map |
| --- | --- |
| [`crates/biorouter/src/config/extension_renames.rs`](../../crates/biorouter/src/config/extension_renames.rs) | Reads the table with `include_str!`, validates it in its tests, and is the API every Rust caller uses: `rename_of`, `current_key`, `all_keys`, `current_tool_name`, `tool_name_aliases`, `project_config` and `project_configs`. |
| `landing/scripts/build-registry.mjs` | Emits the other name of a renamed private extension into the compiled private set. |
| `landing/scripts/check-catalog.mjs` | Holds the BAAM catalog rows to the map (see [Rename an extension id](baam-catalog.md#rename-an-extension-id)). |
| [`ui/desktop/src/utils/extensionRenames.ts`](../../ui/desktop/src/utils/extensionRenames.ts) | The desktop's mirror, pinned to the JSON by `extensionRenames.test.ts`, because desktop code does not import files from outside `ui/desktop`. Edit the two together. |

## Startup and compatibility

A single installation uses the legacy id in shared configuration and in saved chat rosters whose launch configuration matches it. A distinct workflow endpoint retains its own exact name and requires independent private-identity evidence when an older client needs it. Newer clients project that id when loading tools. Older clients consequently match their existing private-extension list, exact-name tool restrictions, managed rules and hooks. The stored command, URL and installation directory remain usable, including mixed-case directory names on case-sensitive filesystems.

Startup reconciles a previously serialized current id under the package locks. It preserves custom mapping keys and refuses a collision with an unrecognized row. When both installations exist, each keeps its stored id and the current id needs a verified legacy-private provenance record. A write that cannot establish that identity is refused. Startup leaves package directories in place. If an earlier candidate stopped after moving a package, its journal identifies the exact installed directory needed by the saved launch command. Startup never invokes a dependency build.

ChemoinformaticsAgent uses `chemoinformatics-tools`. The two earlier extension IDs, `chemoinformaticsagent` and `chemoinformatics`, project to it only when one installation can be identified. The original configured ID, package directory and saved launch command are preserved. Allows use the exact stored ID once the saved, live and configured implementations agree. Deny and ask decisions apply across all three spellings. The separate skill uses `chemoinformatics`, and BAAM serves the pinned legacy bundle from `BaranziniLab/biorouter-chemoinformatics`.

## What resolves at read

Current clients resolve existing names when they read them. Historical transcripts, workflows, hooks and managed policy retain their original spelling.

- **Configs** go through `project_config`, which gives a config under an old id its new name (so its tools carry the new prefix) and, once the folder has moved, points an argument that names the old install folder (compared as a path, so a trailing separator is the same folder) at the new one. It runs where configs are loaded: the `config.yaml` extension map, a saved chat's roster (`enabled_extensions/v0`) and a subagent's roster, and `ExtensionManager::add_extension_with_origin`, which every add passes through, workflows, recipes and the CLI included. A roster that holds both ids keeps both exactly as they are, so no roster ever holds two configs with one key (see [Both ids configured](#both-ids-configured)).
- **Tool names** are resolved twice. `offered_tool_for_name` (`agents/reply_parts.rs`) maps a model's call to `gptragent__r` onto `gptr__r` only when `gptr__r` is offered to that chat, never by consulting the full roster, so a hidden private tool's name cannot reach a public model. `prefixed_tool_name` at the top of `dispatch_tool_call`, the choke point every tool call passes through, maps it when the running manager holds the new id and not the old one.
- **Permissions, hooks and managed rules** compare restrictions with both spellings. A positive match across spellings requires the saved roster, live clients and persisted configuration to identify the same single implementation. Missing or ambiguous identity permits exact-name approvals only.
- **Extension names given as strings** resolve with `current_key`: a subagent spawn's extension lists, `manage_extensions`, `workspace_set_tools`, the manager's remove and enabled checks, and the extension manager's tool that removes an installed package. That tool also takes `extensions/gptragent` as the folder of a `gptr` entry that still runs from it (the move has not run yet, or never will on a machine that only runs the command line tool), unless an entry of the old id is configured beside it, and it removes the provenance record still keyed `gptragent` that names that folder (`removal_provenance`), so a later reinstall does not leave two records for one registry id.
- **Provenance records keyed by an old id** are found for their current entry: `delete_extension_package` matches a record keyed `gptragent` to the configured `gptr` entry when no `gptragent` entry is configured (`configured_entry_of_record`), so a BAAM package the move has not carried can still be deleted.
- **`available_tools` lists** hold bare tool names (`r`, not `gptragent__r`), so a rename does not touch them.

## Both ids configured

When configuration holds both ids, each identifies its own implementation, command or endpoint.

- **Every config loads exactly as written, under its own id.** The `config.yaml` map, a saved chat's roster, a subagent's roster and a single config added to a chat (`project_config`, `project_configs`, `project_configs_in`) are not projected, the folder argument included.
- **Tool routing** uses the selected installation’s exact name. A name held by a different client in the same roster cannot acquire that client’s permissions.
- **Affirmative decisions** use the exact selected id. Denies, asks, required confirmations and blocking hooks apply under both spellings. New restrictive permission choices are saved under both spellings so older readers can enforce them. An exact-name approval cannot relax a restriction on the other configured installation.
- **One notice.** `config::get_warnings` adds one warning naming both ids, saying to remove one and saying that a deny or an ask for either one's tools applies to both (`both_ids_configured_notice`). The Extensions page shows it above the list, and the command line prints it when a session starts and in `biorouter configure`. Removing the second install, as it advises, keeps the restrictions written before the rename (see the removal paragraph below).

A chat or workflow that holds both ids also loads both under their exact names. A saved positive decision can cross spellings only after the saved roster, running clients and persisted configuration identify the same single implementation. The load notice calls out any ambiguity.

A workflow's list is projected as a list before any session adds it (`resolve_extensions_for_new_session`, which a new chat, `biorouter run --workflow` and a scheduled run all take their list from): one old id becomes the current one, and a list holding both keeps both. The command line and the scheduler used to add a workflow's list raw, so a later add of the configured `gptr` to that chat read the projected entry as the other id and loaded the one install twice.

Removal records which separately installed id survived. Subsequent starts and ordinary config writes preserve its stored id, removal selector and exact approvals, including when its current name needs a legacy-private provenance record.

- **Permission choices** retain the surviving installation’s grants and any applicable restrictions. Allowances granted only to the removed installation are discarded.
- **Saved chats** lose the selected implementation. A historical single entry is retained when its complete launch configuration matches the survivor. A roster holding both installations loses the selected one.

Settings and the CLI display the current id for a single installation. The settings dialog and interactive CLI capture the stored removal id from that row. The CLI list also prints the stored selector when it differs, and JSON exposes it as `removal_id`. A direct CLI removal takes that selector. They use the launch directory of an owned package, including a previous folder spelling. Repeating removal preserves a surviving alias and leaves workflow-only entries intact. The CLI and daemon share durable permission decisions.

A permission choice is matched by its full `<id>__` prefix, so removing `gptr` never takes the choices of an extension whose name merely begins with `gptr`. Once one entry is left, the rename resolves again and shared configuration keeps the legacy identity of the surviving installation.

## Privacy

The registry generator includes both ids of a renamed private extension in the compiled private set and the desktop mirror. A single installation keeps its legacy name in durable configuration and new saved rosters, so an older client enforces its existing private classification and exact-name policy. A current id that shares configuration with a separate old id requires a legacy-private provenance record. See [Privacy tiers](../security/privacy-tiers.md).

A rename never changes a tier. gptr was private under both ids until owner decision 63 (2026-12-05) made it public under both, `gptr` and `gptragent`. The identity records above still serve builds older than that decision, which keep treating gptr as private, and a chat that already used it stays private.

A server added by hand under either spelling of a private extension, such as `cdw` or `cdwagent`, is classified Private by current clients. A conflicting receipt blocks an attempt to publish the current id as a separate installation.

## Installers

A fresh installation uses the current name for its package directory and public tool names. A single installation uses the legacy id in shared configuration. Its launch path and entry point use the files actually installed. Unrelated extension names retain the manifest spelling.

A manifest that names the extension is only worth checking if it is the manifest installed. Every installer (the install transaction, the `biorouter serve` browser install, the desktop's file install and the updater) applies [the archive entry rule](installing-an-extension.md#the-archive-entry-rule) to the whole bundle before it reads any entry, validates from the one parsed map it then writes, writes it without ever writing through what the install folder already holds, reads every extracted file back, and puts the install folder back as it was when any of that, or `uv sync`, fails. So a second spelling of the manifest (`./manifest.json`, `x/../manifest.json`, `MANIFEST.JSON`, or `manifeſt.json`, refused for being outside ASCII) refuses the bundle on every surface, so does an archive two readers would read differently (bytes before it, two central directories), a link already inside the install folder cannot carry a second entry onto the checked manifest, and the two that validate and install in separate requests (the browser install and the desktop's file install) check again, from the map they write, that the manifest installs under the name the install was asked for, and write the config entry from the manifest that second request checked.

Settings, CLI purge and the agent removal tools validate the selected entry’s owned package directory, including an existing legacy or mixed-case name. They acquire the shared package lease before staging files for removal.

The agent marketplace installer, CLI claim resume, desktop Browse and browser Browse pin the installed identity before mutation. An explicit registry extension name is compared with the checked manifest. An older registry row may have a versioned id and no explicit extension name. A parked claim retains the previously checked manifest identity when the CLI re-fetches its source.

## The updater rules

The desktop app checks installed extensions for updates in the background. Until R it asked `releases/latest` of the repository in the installed manifest, took the first asset whose name ended in `.brxt`, and extracted it over the installed folder with no check of the asset's name, the bundle's manifest or a digest.

That rule breaks under a rename. GitHub lists release assets in case-insensitive name order, not upload order, so `gptr.brxt` and `gptr-X.Y.Z.brxt` sort before `gptragent.brxt` (observed on Broccolito/gptr's releases, not tested by uploading). A `gptr`-named bundle can have a `gptr` script and no `gptragent` script (as gptr pull request 132 builds it, and as the 1.5.0 re-cut ships), and an install whose config runs `gptragent` stops starting when that bundle is extracted over it. So, until gptr's 1.5.0 re-cut (published 2026-12-06), `releases/latest` of Broccolito/gptr kept only `gptragent`-named bundles, and the `gptr`-named bundle shipped only on prerelease tags that were never latest (`bridge-v1.4.0`, `bridge-v1.5.0`). Now gptr's own latest release, `v1.6.0`, carries `gptr.brxt` and no `gptragent`-named bundle; what that means for an older desktop build is in [The gptr turn-on](#the-gptr-turn-on).

From R, the updater (`ui/desktop/src/utils/extensionUpdater.ts`, which asks `extensionReleaseSource.ts` where a release comes from):

1. **Checks the actual installed directories.** A sole legacy or mixed-case directory can update in place. When both directories exist, the updater skips the legacy one and rechecks the sibling and installed manifest after acquiring the package lease.
2. **Follows BAAM for a listed extension.** When exactly one registry row names one of the extension's ids (the live registry, its last good copy, or the copy bundled with the app), the version is the row's version and the bundle is the row's `download` URL (`https://github.com/<owner>/<repo>/releases/download/<tag>/<filename>`, with the row's `filename`). The digest is that asset's `digest` from GitHub's release API for that tag, because `registry.json` v2 has no digest field. A prerelease that is never latest is reachable this way too. Two matching rows: no update, and a log line.
3. **Takes only `<installed id>.brxt` otherwise.** An extension BAAM does not list updates from `releases/latest` of its manifest's repository, and only from the one asset whose name is exactly its id plus `.brxt`.
4. **Refuses a bundle without a verified digest.** A release asset without a `sha256:` digest is not applied, and a bundle whose bytes do not hash to it is refused before the archive is opened.
5. **Refuses a bundle that is not the installed extension.** The bundle's manifest name must be one of the installed extension's ids (the installed name or its rename target), its entry point must equal the installed one, and its version must equal the release's.
6. **Extracts safely and can undo.** The bundle is read once and checked whole by [the archive entry rule](installing-an-extension.md#the-archive-entry-rule) before the install is touched: an entry name that is not one plain path, a link, or two entries that name one path on a case-insensitive disk refuse it. The manifest check above reads `manifest.json` from that map, and the map is what is extracted, so the manifest that steers every later check (its name picks the registry row, its entry point is what the next bundle is held to, its repository is where an unlisted extension's releases come from) is the one that was checked. Two layers stay for what no rule over names can see: an entry that would land on a file an earlier entry wrote (an existing hard link or link inside the folder) is refused while extracting, and every extracted file is read back and must be the bytes that were checked. A refused or failed update restores the backup taken before extraction.
7. **Reads at most 256 MiB.** A bundle is held in memory whole so its digest can be checked before anything is written, so the download is refused past that size, by the size the server states and by the bytes received.
8. **Reports a refused release once per run.** A bundle refused for what it is (its manifest or its entries) is refused the same way at every check, so it is reported once in a run of the app and skipped silently after that. A new release has a new digest and is judged again. A digest mismatch or a network failure is not remembered, because a retry can pass.

**Whose word the digest is.** The digest comes from GitHub's release API for the same repository the bundle is downloaded from, so it proves the download is the file GitHub published, and nothing more: a party who can change the release can change the asset and its digest together. What decides which release is installed is the registry row (for a listed extension) or the manifest's repository (for any other), and the manifest checks above. The catalog's own reviewed `release.sha256` is not served to clients, because `registry.json` v2 cannot carry it; a registry v3 read only by new clients could carry it and make the catalog the trust root.

**Which release an install follows.** Since 2026-11-28 BAAM's gptr release is gptr's own (Broccolito/gptr), carried now by the `gptr` row (the `gptragent` row it superseded was removed with its listing on 2026-12-06). That row is now `v1.6.0`, asset `gptr.brxt`, so an install of the archived GptrAgent 0.1.x (repository Broccolito/GptrAgent) and an install of gptr 1.3.1 or 1.4.0 (repository Broccolito/gptr) both follow it to 1.6.0, and rule 5 refuses both there, because they start `gptragent` and the new bundle starts `gptr` (see [The gptr turn-on](#the-gptr-turn-on)). Before R the updater took `releases/latest` of each install's own repository, so a 0.1.2 install never left the archived repository. Moving the row is an ordinary catalog release (see [Release a new version of an extension](baam-catalog.md#release-a-new-version-of-an-extension)).

## Why registry v2 cannot carry a minimum app version

The natural way to move BAAM to `gptr` safely would be a row that says which Biorouter version can install it. `registry.json` v2 cannot say that:

- Every daemon since v1.90.0 parses it with `deny_unknown_fields` (`RawRegistry` and `RawExtension` in [`crates/biorouter/src/marketplace.rs`](../../crates/biorouter/src/marketplace.rs)) and falls back to a stale copy when it meets an added field, so a new field breaks the marketplace for every older client.
- `validate_metadata` refuses any `version` other than 2, so a v3 document at the same address is refused by every older client.
- No existing field can hold it. `version` is the extension's own version, the asset URL may carry no query and no fragment (`validate_https_url`), and its last segment must equal `filename`.

Old clients read the live registry, so once it names `gptr.brxt`, a client older than R can install the `gptr`-named bundle while knowing nothing of the rename, and it shows a `gptragent` install as not installed. BAAM kept pointing at `gptragent.brxt` until 2026-12-02 and then served `gptr.brxt` from the `bridge-vX.Y.Z` prereleases. It now serves `gptr.brxt` from gptr's own `v1.6.0` release, which is also what `releases/latest` serves, so a client older than R meets the risks described in [The gptr turn-on](#the-gptr-turn-on). A registry v3 at a new address, read only by new clients, could carry a minimum version and a digest later.

## The BAAM switch

After 1.94.7 shipped with the map, one catalog pull request moved BAAM to the new ids. Each switched extension has a new active row and a card under its new id and display name, its old row is `superseded_by` the new id, and `registry.json` publishes the new id as `id` and `extension_name`. At the switch no repository had published a new-named bundle on `releases/latest`, and none may (see the updater rules above), so every switched row downloaded its legacy-named bundle from the pinned release. Every row but `gptr` still does. A client that carries the map accepts that pairing. A client older than 1.94.7 does not know the map, so it can refuse that pairing, which is the cost the owner accepted when the switch was approved. An extension already installed keeps working in every version.

`chemoinformaticsagent` is not switched: its approved id `chemoinformatics` is also the id of the `chemoinformatics` skill, and the catalog's one-name rule (D2) refuses that without an owner decision. [The BAAM catalog](baam-catalog.md#rename-an-extension-id) lists what a switch changes.

gptr was switched with the rest, on its legacy bundle. It is the exception now: its row installs gptr's own named bundle, `gptr.brxt` on the `v1.6.0` release of Broccolito/gptr, which is GitHub Latest (see [The gptr turn-on](#the-gptr-turn-on)).

### The gptragent listing was removed

On the owner's decision of 2026-12-06, BAAM no longer lists `gptragent`. Its superseded catalog row, its line in the Moved and retired list, the "Replaces GptrAgent." sentence on the `gptr` card and its credits entry are gone, and the `gptr-session-records` credentials row is used by `gptr` alone. The compiled rename stays: the `gptragent` to `gptr` row of the map and its desktop mirror, and the `gptragent` entries of both privacy retraction lists (`RETRACTED_PRIVATE_EXTENSIONS` in `crates/biorouter/src/privacy/registry_live.rs` and `RETRACTED_PRIVATE_EXTENSION_KEYS` in `ui/desktop/src/components/baam/privateSet.ts`). So an install stored under either id keeps working as before, and its tools, approvals and rules resolve as they did.

`gptragent` is the one renamed id with no catalog row, an exception to the rule that a superseded row keeps its id ([The BAAM catalog](baam-catalog.md#the-catalog-files)). The `gptr` row keeps `gptragent` in `aliases`, which no page or generated file publishes, so the id stays reserved (rule D2), and because the map still renames it, a `gptragent` row that came back would have to record `renamed_locally_to: "gptr"` like any renamed row.

## The gptr turn-on

The catalog's active `gptr` row (repository `Broccolito/gptr`, alias `gptragent`, version 1.6.0) installs `gptr.brxt` from gptr's own `v1.6.0` release, published 2026-12-31 and GitHub Latest. It got there in four moves: on 2026-12-02 from `v1.3.1` `gptragent.brxt` to `gptr.brxt` on the `bridge-v1.4.0` prerelease, on 2026-12-05 to `bridge-v1.5.0`, on 2026-12-06 to the `v1.5.0` re-cut, then to `v1.6.0`, whose bridge code is the same. Its `release.sha256` is `e66a5edbcde7e6dde4a9f65c1f2fee110ceeca3e93f384b79d9755eab9b03725`, the `gptr.brxt` line of the release's `SHA256SUMS` and GitHub's digest for the asset. The tag is a plain `vX.Y.Z`, so the row needs no `release.legacy_tag`. `registry.json` and its desktop fallback publish `id: "gptr"`, `extension_name: "gptr"` and the `v1.6.0` download, and the card's link points there. Until 2026-12-06 the `gptragent` row was `superseded_by:gptr` and the card said "Replaces GptrAgent"; both left with the listing (see [The gptragent listing was removed](#the-gptragent-listing-was-removed)).

The bundle's name, display name and entry point are all `gptr`, and its `pyproject.toml` has one script, `gptr`. The bundles before it did not start `gptr`: `v1.3.1` shipped `gptragent.brxt`, and the `bridge-v1.4.0` and `bridge-v1.5.0` prereleases shipped a `gptr.brxt` built by renaming only the manifest's `name` and adding a `gptr` script beside `gptragent`, so they kept the entry point `gptragent`. The manifest declares no minimum Biorouter version and nothing about privacy. gptr is a public extension from the Biorouter release after 1.94.9; 1.94.9 and earlier treat it as private and give its tools only to private models (see [Privacy](#privacy)).

What existing installs do, by the updater rules above:

- **A new install** gets 1.6.0 and launches `gptr`. A current client still stores a sole install under `gptragent` in shared configuration for older clients (see [Startup and compatibility](#startup-and-compatibility)).
- **An install of the `v1.5.0` release** starts `gptr`, so the updater moves it to 1.6.0.
- **An install of 1.4.0 or older** (GptrAgent 0.1.x, gptr 1.3.1 or `bridge-v1.4.0`) starts `gptragent`. The updater follows the row to 1.6.0 and refuses the bundle by rule 5 ("The downloaded bundle starts gptr, but this install is set up to start gptragent."). The install keeps working on its old bytes and needs a reinstall. Installing the new `gptr.brxt` over it reuses its folder and configuration entry and moves it to the `gptr` entry point (measured with the 1.94.9 command line tool and a fixture bundle).
- **An install of the `bridge-v1.5.0` prerelease** starts `gptragent` too, so the updater refuses 1.6.0 there in the same way. While the row said 1.5.0, it called that install up to date.
- **A desktop app older than 1.94.7** updates from the first `.brxt` of `releases/latest` of the installed manifest's repository, with no check. For an install whose manifest names Broccolito/gptr (every bundle released with gptr since 1.3.1) that is now `gptr.brxt`, which it extracts over an install whose configuration runs `gptragent`, a script the new bundle no longer has; a reinstall fixes it. Installs whose manifest names the archived Broccolito/GptrAgent are not touched.

This page used to set an entry point prerequisite for the turn-on: a `gptr`-named bundle that keeps the `gptragent` entry point, or a daemon that rewrites the configured entry point when an update changes it. The bridge prereleases met the first, so the updater moved existing installs to them. The re-cut starts `gptr`, and no Biorouter release rewrites a configured entry point on update (the daemon's update route refuses an entry point change too), so a reinstall is what moves an older install to `gptr`. The registry copies bundled with older apps still name the earlier releases (`v1.3.1` for 1.94.7, `bridge-v1.4.0` for 1.94.8 and 1.94.9), and an app reads its bundled copy when the live registry cannot be read, so those releases stay published.

## Tests

```bash
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib config::extension_renames
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --test extension_rename_migration
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib privacy::
node --test landing/scripts/check-catalog.test.mjs
node --test landing/scripts/build-registry.test.mjs
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- extension_rename extension_manager_extension extension_install config::permission
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- extension_install::archive agents::extension_manager::tests::adds_of_both_ids
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- with_both_ids_configured hooks:: security::policy managed::
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter --lib -- config::extensions a_session_load_puts_the_both_ids_notice
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-server --lib -- routes::shell
BIOROUTER_DISABLE_KEYRING=true cargo test -p biorouter-cli --lib -- a_list_holding_both_ids
cd ui/desktop && npx vitest run src/utils/extensionRenames.test.ts src/utils/extensionReleaseSource.test.ts src/utils/extensionUpdater.test.ts src/utils/safeZip.rule.test.ts src/utils/safeZip.test.ts src/utils/safeZip.symlinkBoundary.test.ts src/components/extensions/ExtensionConfigWarnings.test.tsx src/utils/extensionErrorUtils.test.ts src/components/BrxtInstallModal.test.tsx
```

## Related documentation

- [The BAAM catalog](baam-catalog.md): the catalog rules a rename works within, and the short procedure for the next one
- [Installing an extension, and where its credentials go](installing-an-extension.md): the install surfaces and the updater
- [Privacy tiers](../security/privacy-tiers.md): the compiled private set and why a renamed extension keeps both ids in it
- [Extensions and skills](README.md): the folder index
