# The BAAM catalog

> **What this is.** How the tracking system behind BAAM (the Biorouter AI Agent Marketplace) works: the catalog files in `landing/catalog/`, the files generated from them (the declarations channel and the icon map among them), the checks that hold them to the page, and how to add, update, merge, retire or rename an extension or a skill.
> **Status:** Current. Added 2026-11-22 with the BAAM refresh; provenance records added 2026-11-28; the declarations channel added 2026-12-03; the released floor check added 2026-12-04; several pinned skill additions added 2026-12-05; the mirror leaves out cross-kind baseline entries since 2026-12-06; the icon mirror and `icons.json` added 2026-12-16. 66 extension rows (28 active) and 200 skill rows (187 active), both catalogs in format 2.
> **Audience:** anyone who changes a BAAM card, releases an extension or a skill, or reviews such a change.

## Why there is a catalog

`landing/baam.html` holds the cards, and `landing/registry.json` is generated from them. Neither can say what an item used to be, what replaced it, what job it owns, or where its content came from, and `registry.json` cannot grow a field: every daemon since v1.90.0 parses registry v2 with `deny_unknown_fields` and falls back to a stale copy when it meets one. So every extra fact lives beside the page, in `landing/catalog/`, and a check holds the two together. Credits travel the same way: `landing/credits.json`, generated from the catalogs, carries what the registry cannot, and so does `landing/declarations.json` for the item data a released app acts on (see [Declarations](#declarations)).

## The catalog files

| File | What it holds |
| --- | --- |
| `landing/catalog/extensions.json` | One row per BAAM extension, active or not: id, display name, repository, group (`ucsf`, `tools` or `adapters`), version, status, aliases, job, licence, privacy and affiliation, the release (tag, asset, SHA-256), bundled skills, a provenance record (`source` and `contributors`), boundaries with look-alikes and a history. Retired rows say why and what to use instead. A row whose id Biorouter renamed locally records the new id in `renamed_locally_to`. An optional `min_biorouter` (a plain `MAJOR.MINOR.PATCH`) names the oldest Biorouter the item needs; it must be a published stable Biorouter release at or below the latest one, and it is published only in `declarations.json`. |
| `landing/catalog/skills.json` | A mirror of `catalog.json` in BaranziniLab/biorouter-skills at `source_commit`, with app holds and any approved additions applied and without its cross-kind baseline entries (see below). Each row carries the same provenance record. Skills are tracked where their content lives, so a pull request there changes a skill and its row together. |
| `landing/catalog/credentials.json` | The credential rows of `declarations.json`: each names a credential store or token command a command line tool keeps, and the catalog items that use it. See [Declarations](#declarations). |
| `landing/catalog/credentials-sources.json` | Where each credential row comes from: per row id, the upstream project, the commit read, the files or pages, the date, what they show (naming, after "Not in the row", any place or command a source shows that the row does not list yet), and an `unverified` list for anything no source shows. No script reads it; a reviewer checks a row against it. |
| `landing/catalog/icons/<kind>/<id>.svg` | The icon mirror: one file per listed skill, extension and workflow, equal to the `icon.svg` in its package at the released version. A person fetches it with `sync-icons.mjs` and commits it. See [Icons](#icons). |
| `landing/catalog/jobs.json` | The job vocabulary, the jobs Biorouter itself owns (built-in extensions and skills), the required jobs with their owner or the round that plans one (the gap list), and the look-alike screen settings. |

A row's `status` is `active`, `retired`, or `superseded_by:<id>` (for a skill, also `superseded_by:builtin:<name>`). An id never moves: a merged or retired item keeps its row, and its id stays reserved. One exception, on the owner's decision of 2026-12-06: the superseded `gptragent` row was removed with its BAAM listing, while the compiled rename `gptragent` to `gptr` stays so existing installs keep working, and the `gptr` row keeps `gptragent` in `aliases` so the id stays reserved ([Extension id renames](extension-renames.md#the-gptragent-listing-was-removed)).

`extensions.json` and `skills.json` say `"format": 2`, which means every row records its provenance: the origin (`in-house`, `ideas-derived`, `adapted` or `third-party`), every source with how it was used, the ideas, data and services it credits, and its contributors. [Provenance and credits](provenance.md) describes the record and the lines generated from it. `jobs.json` and `credentials.json` are at format 1.

## The generated files

`node landing/scripts/build-registry.mjs` writes six files in three directories, together, under one lock. Never edit them by hand.

| File | What it is |
| --- | --- |
| `landing/registry.json` | The marketplace catalog the app reads, from the page's static cards. |
| `ui/desktop/src/components/baam/registry.fallback.json` | The app's bundled copy of the registry. |
| `crates/biorouter/src/privacy/registry_private.rs` | The private extension set compiled into the CLI and the daemon. |
| `landing/credits.json` | One credits entry for every catalog row, active or not: its credit line, origin sentence, sources, ideas, data and services, people, earlier versions and links to its licence files and full record. |
| `ui/desktop/src/components/baam/credits.fallback.json` | The app's copy of `credits.json`, byte for byte the same. |
| `landing/declarations.json` | The declarations channel, from `extensions.json` and `credentials.json`. The app's crates embed it at build time and fetch the published copy. See [Declarations](#declarations). |

`node landing/scripts/write-credits.mjs` writes the credit text into `landing/baam.html`: the line under every card's description, the curator line of each shelf and of the footer, and each skill card's `data-version` and `data-license` from its row.

`node landing/scripts/write-icons.mjs` writes `landing/icons.json` and the static card tiles in `landing/baam.html` from the icon mirror. See [Icons](#icons).

## The rules

The shared rules are in `landing/scripts/lib/catalog-rules.mjs`, a verbatim copy of `scripts/lib/catalog-rules.mjs` in biorouter-skills. Change both together.

- **D1, one job, one owner.** No two active items share a job, and none claims a job in `jobs.json` `builtin`. A bundled adapter skill's job ends in `.tool-usage` and names the BAAM skill that holds the method.
- **D2, one name.** Ids, display names, aliases and Biorouter's own skill and extension names (read from this repository's source) are one namespace. A retired row may hand its name to the active item that took over its job with `retired.name_passes_to`, as UCSFHPCAgent hands its name to the `ucsf-hpc` skill. A renamed extension's superseded row stays reserved under its old id, and the old id often folds to the new row's name (`cdwagent` and `cdw`) or to the skill the new row bundles; `check-catalog.mjs` counts that row as covered when its successor is among the owners, so the rule still refuses a real second owner.
- **D3, look-alikes.** Two active extensions whose text scores at or above `similarity_threshold` (token-set Jaccard over display name, summary and keywords) need a `distinct_from` boundary on one of them. Skills are screened in biorouter-skills, which reads each `SKILL.md`. A "Replaces <old name>." sentence is redirect metadata for D4 and is left out of the scored text, since every renamed row carries one.
- **D4, redirects are complete.** A `superseded_by` target exists, is active and lists the old id, and the old id's bundled skills, in `aliases`. On the page, the target extension's card says "Replaces <old name>", and the target skill's card carries the old id in `data-tags`, so a search for the old name finds it.
- **G1, gaps.** Every required job has an active owner, or a `planned` entry, which prints a warning.
- **PV1 to PV13, provenance.** Every row has an origin that agrees with its sources, complete sources, a licence that names what ships, contributors, and a credit line of at most 120 characters. The row rules are the second half of `catalog-rules.mjs`; this repository runs them over the extension rows, and biorouter-skills runs them, with its folder rules, over the skill rows. [Provenance and credits](provenance.md) lists each rule.

`baseline_violations` in either catalog lists failures that exist on purpose, each owned by a work package. An entry whose work package is in `done_work_packages`, or one that no longer fails, is itself a failure.

biorouter-skills marks an entry `cross_kind` when the failure it accepts lies between its catalog and this repository's catalogs (`jobs.json`, `extensions.json`) as they stood at the app commit its catalog workflow pins (`APP_CATALOG_SHA`). This repository judges those rules on its own catalogs as they are now, so `sync-skill-catalog.mjs` leaves every cross-kind entry out of `skills.json`, and the mirror comparison projects upstream the same way (`landing/scripts/lib/mirror-baseline.mjs`). The check here therefore accepts no cross-kind failure: when a skill claims a required job, `jobs.json` must name it as the owner. The skills repository removes its entry when it moves `APP_CATALOG_SHA` to an app commit that names the owner; until then its entry is not read here.

## What the check compares with the page

`node landing/scripts/check-catalog.mjs` reads the catalogs, `landing/registry.json` and the parts of `landing/baam.html` the registry does not carry. It fails when:

- a card has no active row, or an active row has no card;
- a card's name, group or category, licence, privacy, affiliation, version or download URL differs from its row (an extension's download is `https://github.com/<repository>/releases/download/<release.tag>/<release.asset>`);
- an extension row's `summary` or `keywords` differ from its card's description and tags;
- a skill card's `data-version` differs from its row's version;
- a superseded or retired row is missing from the Moved and retired list (`<details id="baam-moved">`), or appears twice, or the list names anything else;
- a hand-written count on the page (the tab counts, `count-adapters`, `count-core`, `count-dev`, `count-bio`, the packaged skills note) differs from what the catalogs give;
- **PV14, the page's credits:** a card has no `<p class="item-credit">` right after its description, has two, or says something other than its row's credit line; a shelf or the footer lacks its one curator line, or a shelf's line is not its last element; a credit or curator element sits outside the card, shelf or footer that should hold it; credit wording sits anywhere else on the page, in a shown attribute such as `title` or `alt`, or in the panel text of `landing/baam-details.js` (PV13's phrases, the extension lines' "extension by the Baranzini Lab", the origin sentences and the lead of every generated line); `landing/credits.json` or its app copy differs from what the catalogs generate; or an active row has no entry in `credits.json`;
- **PV15, the extension rows' credits:** a third-party extension names no program it bundles, launches or forwards calls to; an adapted or third-party row names no outside source it copies, bundles or launches; a bundled or launched source lacks a name, a version or commit, a licence, a credit or a `what`; a data or service entry lacks a name, an http(s) address or terms; a row still carries `third_party`, which format 2 folds into `source.upstreams`; or an active row's summary or card text carries an extension line or other credit wording that PV13's shared phrases miss;
- `landing/registry.json` has a key registry v2 does not hold, at the top, on an extension card or on a skill card (rule `registry-keys`; the key sets are `REGISTRY_V2_KEYS`);
- an extension row's `min_biorouter` is not a plain version, or `credentials.json` is missing, has a key the app would ignore, a row the floors refuse, a duplicate id, or a `used_by` that names no extension or skill row (rule `credentials`; retired rows count), or a credentials row is not one the owner approved, or an approved row matches no row (rule `credentials-approved`, see [Declare something](#declarations)), or, from the command line, the committed `declarations.json` would not load in the app, would lose a row there, or differs from what the catalogs build (rule `declarations`). These rules have no baseline;
- a row whose id or `manifest_name` Biorouter's rename map (`crates/biorouter/src/config/extension_renames.json`) renames does not record the new id in `renamed_locally_to` and in `aliases`, or a row records a rename the map does not hold;
- a rule above fails.

`build-registry.mjs` runs the same check on the registry it has just built, before it writes or compares anything, so the six generated outputs can never be regenerated while a catalog disagrees with the page.

| Command | What it adds |
| --- | --- |
| `node landing/scripts/check-catalog.mjs` | The check above. |
| `node landing/scripts/check-catalog.mjs --skills-repo <biorouter-skills checkout>` | Compares the mirror with that checkout's `catalog.json` at `source_commit`, and `landing/scripts/lib/catalog-rules.mjs` with that checkout's `scripts/lib/catalog-rules.mjs` at the same commit. |
| `node landing/scripts/check-catalog.mjs --remote` | The same two comparisons against the copies on GitHub at `source_commit`, and the released floor check below. The landing deploy runs this. |
| `node landing/scripts/check-catalog.mjs --released-private` | Checks that every active private extension row is covered by the published app release pinned in `RELEASED_PRIVATE`: that release compiled the row's key into `registry_private.rs`, or it is at or above `RECORDS_TIER_AT_INSTALL_SINCE` (see [Add an extension or a skill](#add-an-extension-or-a-skill)). It also runs the released floor check: every extension row's `min_biorouter`, retired rows included, must name a published, non-draft, non-prerelease Biorouter release (tag `v<min_biorouter>`) at or below the latest one (rule `released-floor`), because the app refuses an install on any version below the floor. With both flags it runs once; with no row carrying a floor it makes no request. It reads the release and its tag, and the floor check reads the app's releases, through GitHub's API with `GITHUB_TOKEN` (else `GH_TOKEN`) when one is set, sent to `https://api.github.com` only and never on a redirect; the Frontend workflow and the landing deploy pass the job's read-only `github.token`, because unauthenticated reads from a hosted runner share 60 requests an hour and fail with HTTP 403 at random. |
| `node landing/scripts/check-catalog.mjs --remote-repos` | PV16: each active extension repository's `README.md`, `NOTICE` and `manifest.json` on its default branch, against its row ([Provenance and credits](provenance.md#pv16-the-extension-repositories)), and its `icon.svg` at the release tag, which must pass the icon check and equal the mirror's copy byte for byte. Opt-in, and not part of the deploy's run. |
| `node --test landing/scripts/check-catalog.test.mjs` | The calibration of D3 against the baseline catalog, and one mutant per rule, PV14, PV15 and PV16 included. |
| `node landing/scripts/write-credits.mjs` | Writes the credit lines, the curator lines and the skill cards' `data-version` and `data-license` into `landing/baam.html`. |
| `node landing/scripts/write-credits.mjs --check` | Writes nothing; fails and names the first sites that differ. |
| `node landing/scripts/build-registry.mjs --check` | Writes nothing; fails when any of the six generated files differs from what the page and the catalogs give. |
| `node --test landing/scripts/declarations.test.mjs` | The declarations floors against the shared case table, the document parser, and the committed `declarations.json` against the catalogs. |
| `node landing/scripts/sync-icons.mjs [--only <kind:id>,...]` | Fetches each listed item's released `icon.svg` into the icon mirror. A person runs it, never CI. |
| `node landing/scripts/write-icons.mjs` | Writes `landing/icons.json` and the static card tiles from the mirror. With `--check`, writes nothing and fails when either is stale. |
| `node --test landing/scripts/icon-check.test.mjs` | The website's icon reader against the app's case table, `sync-icons.mjs` and `write-icons.mjs`, and the rule that a card's picture is its own icon or its kind's plain mark. |

The three remote checks try a read again, after 5 and after 20 seconds, when GitHub does not answer, answers late or answers HTTP 408, 429 or 5xx. One run makes at most 12 such extra tries, so an outage still fails it within minutes.

The Frontend workflow and `just check-registry` run the check and its tests, `node --test landing/scripts/declarations.test.mjs`, and `node --test landing/scripts/credits.test.mjs`, which also holds the committed page to what `write-credits.mjs` writes; the landing deploy runs them with `--remote` before it publishes. The Frontend workflow, `just check-shelf` and the landing deploy also run `node --test landing/scripts/baam-credits.browser.test.mjs`, which reads every card's credit line, the curator lines and an opened Provenance and credits row in Chromium.

## Declarations

`registry.json` cannot grow a field: every released app parses registry v2 with `deny_unknown_fields`, so one new key there makes every released app reject the whole live registry. Item data that a released app acts on travels instead in `landing/declarations.json`, published at `https://biorouter.ucsf.edu/declarations.json` beside `registry.json`. `check-catalog.mjs` holds `registry.json` to exactly its v2 keys, so the trap cannot be hit again.

Format 1, with invented names:

```json
{
  "format": 1,
  "extensions": { "example-notes": { "min_biorouter": "1.95.0" } },
  "tool_kinds": [
    {
      "id": "example-notes",
      "version": "1.2.3",
      "bundle_sha256": "<64 lowercase hex>",
      "tools": { "search": "read", "send": "consequential" }
    }
  ],
  "credentials": [
    {
      "id": "example-cli",
      "used_by": ["example-notes"],
      "stores": ["**/.example-cli/token.json"],
      "token_commands": [{ "programs": ["example-cli"], "path": [["auth"], ["print-token"]] }]
    }
  ]
}
```

| Field | Written from | How the app uses it |
| --- | --- | --- |
| `extensions.<id>.min_biorouter` | The optional `min_biorouter` of a row in `extensions.json`. | From the loaded document only, to refuse an install before the download. The manifest check stays authoritative. |
| `tool_kinds` | Nothing yet; the build writes an empty list. | The embedded rows and the loaded rows, kept apart for the rules that read them. |
| `skills.<id>` | Every row of `skills.json` that has a `release`: its `version`, the release asset's `sha256`, `kind` (`skill` or `bundle`), `status` (`active`, `retired`, or `superseded` with `replacement`, translated from `superseded_by:<target>`) and, for a bundle, its `components` in that release. | The update engine's published side ([Automatic updates for BAAM skills](skill-updates.md)): a folder whose receipt names the published digest is up to date, any other digest is an update unless the version is older. Read row by row (`marketplace_declarations::skill_release`), so a bad row drops that skill and never a credential row. |
| `credentials` | The rows of `credentials.json`. | The secret guard's set: the compiled floor, plus the rows of the copy the release embeds, plus the rows of the last good copy when the process first uses the guard, plus every row a live load declares while the process runs. Declared rows only add: a row added live and later removed from the catalog keeps applying until the process ends, and the next process, which starts from the newer last good copy, no longer holds it. A row a release shipped stays until the next release. Nothing is kept as a union across processes. |

**How the app reads it.** `crates/biorouter-mcp/src/secret_guard/declared.rs` embeds the file at build time (`EMBEDDED_DECLARATIONS`) and parses its credential rows, with those of the last good copy, at the guard's first use, so they apply in every process with no call. `crates/biorouter/src/marketplace_declarations.rs` parses the other fields and reads credential rows through the same parser, so the two cannot disagree, and after each live load it hands the loaded rows to the guard with `declare_credentials`. [The secret guard](../security/secret-guard.md#declared-credential-rows-op-p0-03) describes how a row is enforced. The reader is tolerant where registry v2 is strict:

- an unknown field, at any level, is ignored;
- a row whose known fields fail the floors below is dropped on its own, and the drop is logged once;
- a `format` above 1 refuses the document, and the last good copy stands;
- a document over 1 MiB is refused.

The loaded document is the live one when it parses, else the last good copy (`state/marketplace/declarations-last-good.json`, written only after a live copy parses), else the embedded one. A process that has not loaded a live copy reads the last good copy once, synchronously, at first use, and falls back to the embedded copy. The daemon fetches the live copy once in the background when it starts, and the marketplace tools fetch it beside the registry. The fetch and the last good copy are the helper `credits.json` uses too (`load_sibling_document` in `crates/biorouter/src/marketplace.rs`).

**The floors.** The build check and the app parser apply the same floors, held by one case table, `landing/scripts/lib/declarations-cases.json`, which `declarations.test.mjs` and the tests of both Rust parsers read. The table states each rule in words and lists passing and refused cases with the reason each refusal gives. In short:

- Ids follow the catalog id rule: at most 128 bytes of lowercase letters, digits, `.`, `_` and `-`, starting and ending with a letter or digit, with no `..`.
- A store glob starts with `**/`, is printable ASCII, has no `!`, no backslash and no empty, `.` or `..` segment, closes every `[`, and is at most 256 characters; a row holds at most 32 globs and 2,048 characters of them. Its anchor, the literal segments before the first segment holding `*`, `?` or `[`, needs two segments of which one counts, or one counted segment that starts with `.`. The shared folders `.config`, `.local`, `.cache`, `share`, `state`, `Library`, `Application Support`, `Preferences`, `AppData`, `Roaming` and `Local` do not count.
- A glob that matches any file of the table's fixture home, ordinary files across macOS, Linux and Windows layouts that are never credentials, or a folder above one, is refused. That catches what a shape rule cannot, such as `**/.env.example`.
- A token command has 1 to 16 programs, each a bare name of `[A-Za-z0-9._+-]` (at most 64 characters) or a `**/` glob with a literal folder segment and a bare last segment; a `path` of up to 4 levels of 1 to 8 words, at least one level unless a `flag` is given; and an optional `flag` of 1 to 8 names and a `boolean`. A row holds at most 16 commands.
- A credential row names 1 to 64 items in `used_by` and has at least one store or token command.
- A tool kinds row has an exact semantic version (at most 64 characters), 1 to 512 tools, each named in at most 128 characters with no `__` and kinded `read` or `consequential`, and a `bundle_sha256` of 64 lowercase hex, required when any tool is `read`.
- A skills row has a catalog id, a plain version, a `sha256` of 64 lowercase hex, `kind` `skill` or `bundle`, and one of the three statuses; `replacement` appears exactly when the row is superseded, names a plain id or `builtin:<name>` and never the row itself, and must name an `active` row of the same document or a skill Biorouter ships, so no chain or loop can be published; `components` appears exactly for a bundle, with at most 512 names. A row names no address. The one address a skill release may have, `https://github.com/BaranziniLab/biorouter-skills/releases/download/skill-<id>/<id>.zip`, is derived from the id by `skillReleaseAddress` in `declarations.mjs` and `skill_release_address` in `marketplace_declarations.rs`, which the case table holds together; a row carrying any other `download` is refused, and `check-catalog.mjs` fails when a catalog row's `release.tag` or `release.asset` is not `skill-<id>` or `<id>.zip`. At most 4,096 rows.
- `min_biorouter` is a plain `MAJOR.MINOR.PATCH`, with no prefix, pre-release or build. The plain check reads only that shape; `--remote` and `--released-private` also refuse a floor that is not a published stable Biorouter release at or below the latest one (rule `released-floor`), so a data push cannot refuse an install on the latest release.

`build-registry.mjs` refuses to build a row the floors refuse, and writes nothing; `check-catalog.mjs` is stricter still about the source, refusing a key in `credentials.json` the app would ignore, so a typo cannot silently weaken a row. The one key a row may carry that the build never copies is `"id_is_ordinary_word": true` (no other value), which says the row's id is an ordinary English word the harness also uses for its own features: the harness decoupling census (`scripts/check-harness-decoupling.mjs`) reads it so that it does not report the harness's own use of that word, and the census itself spells no such word.

**Declare something.** Add the row to `landing/catalog/credentials.json`, with its sources in `landing/catalog/credentials-sources.json` (read the tool's own code or documentation at a pinned commit; never guess a path), or `min_biorouter` (only a Biorouter version already released) to the extension's row in `landing/catalog/extensions.json`, then run `node landing/scripts/build-registry.mjs` and commit the regenerated `landing/declarations.json` with it. A new field joins the document without a format change, because older apps ignore it. Each credentials row makes the secret guard refuse a read of every store it lists, so `credentials.json` carries only the rows whose stores the guard's compiled floor already refused before they moved to data. Adding a row for any other store adds a refusal, and removing or weakening a row lowers one: each is an owner decision, not a catalog edit. `check-catalog.mjs`'s `credentials-approved` rule refuses any other set of rows until the owner decides and the row's digest, which the check prints, is added to `APPROVED_CREDENTIAL_ROWS` in `landing/scripts/check-catalog.mjs`; it refuses an approved digest that no row matches the same way, until the owner agrees and the digest is taken out, so a changed store or token command fails both ways. The digest is a SHA-256 over the row's `stores` and `token_commands` as `declarations.json` publishes them: the stores are the row's refusals, and the app keeps its token commands for refusals to come. The row's `id` and `used_by` refuse nothing, and `used_by`, which only says which catalog items need the row, changes whenever one of them is added or removed, so renaming a row, changing its `used_by`, adding or removing `id_is_ordinary_word` and reordering the row's keys change no digest and need no decision. `build-registry.mjs` runs the same rule and writes nothing while it fails.

## Icons

Every listed item carries its own icon in its package ([Package icons](package-icons.md)). BAAM keeps a copy, so the page and the app can draw a listed item before anyone installs it.

- **The mirror** is `landing/catalog/icons/<kind>/<id>.svg`, kind `skill`, `extension` or `workflow`, named by registry id. `sync-icons.mjs` fills it from each item's released version, never a default branch: a skill from BaranziniLab/biorouter-skills at the commit `skills.json` was synced from (its `source_commit`, or a pinned addition's own commit), an extension at its release tag in the folder its `.brxt` is built from, and the listed workflow from the `icon: |` block of its YAML in `landing/assets/`. Each file passes the icon check (`landing/scripts/lib/icon-check.mjs`, the website's copy of the app's reader) before it is written. A refused or unreadable file leaves the mirror's copy as it is and fails the run. An item with no icon at its release loses its mirror file.
- **`landing/icons.json`** is written by `write-icons.mjs` from the mirror and published at `https://biorouter.ucsf.edu/icons.json` by `build-pages-artifact.mjs`. It holds numbers and colors only, never SVG: format `version` 1, and under `icons` one entry per `<kind>:<id>` with a `color`, an optional `accents` list and the drawing's `marks`, at most 600 entries and 1 MB. The app reads it as its market map (the live copy, then the last good copy on disk, then the copy compiled into it). An installed item's own file wins over it.
- **The static tiles** in `landing/baam.html` are drawn by `write-icons.mjs` from the checked numbers, with the colors in `data-pi` and `data-pi-accents`. A tile whose listing has no icon goes back to its kind's plain mark, never a picture chosen by its name. The script warns when two listings' drawings are near twins.

The Frontend workflow runs `write-icons.mjs --check` and `icon-check.test.mjs`. It and the landing deploy also run `node --test landing/scripts/baam-icons.browser.test.mjs`, which reads every card's picture in Chromium.

## Common changes

### Release a new version of an extension

1. Release it in its own repository (tag `vX.Y.Z`, equal to `manifest.version`, with `<id>.brxt`, `<id>-X.Y.Z.brxt` and `SHA256SUMS`). A replacement is a minor version bump.
2. In `landing/baam.html`, change the card's version in `.ext-org` and its download link, and its description if the release changed what it does.
3. In `landing/catalog/extensions.json`, change `version`, `release.tag`, `release.sha256` (the line for `<id>.brxt` in `SHA256SUMS`), `summary` and `keywords` to match the card, and add a `history` entry with its `origin` and `licence`.
4. Bring the row's provenance up to date: in `source.upstreams`, the version or commit of every program it bundles, launches or depends on, with its licence and copyright line; every service or dataset it now reaches in `source.data_and_services`; and for an adapter, `source.built_with`.
5. Update the row's tool list in `landing/baam-details.js`, and its `version` and copy in `ui/desktop/src/components/library/extensionDetails.json`, which the app's library page reads.
6. Run `node landing/scripts/write-credits.mjs`, then `node landing/scripts/build-registry.mjs`, then both with `--check`, and the check above.
7. Run `node landing/scripts/sync-icons.mjs --only extension:<id>`, then `node landing/scripts/write-icons.mjs`, so the mirror holds the icon at the new tag.

### Release a new version of a skill

Release it in biorouter-skills, which updates `catalog.json` and the item's provenance record. Then run one command:

```bash
node landing/scripts/sync-skill-catalog.mjs --skills-repo <checkout> --commit <sha>
```

It copies `catalog.json` and `scripts/lib/catalog-rules.mjs` at that commit (the checkout's `origin/main` when `--commit` is left out; the commit must already be on GitHub, or the deploy cannot check the mirror), then runs `write-credits.mjs` and `build-registry.mjs`, so the card lines, each skill card's `data-version` and `data-license`, the registry and the credits files all follow, and it stops at the first failure. Change the card's description by hand if it changed, then run the checks. It does not fetch icons: run `node landing/scripts/sync-icons.mjs --only skill:<id>`, which reads the skill's icon at the commit `skills.json` was just synced from, then `node landing/scripts/write-icons.mjs`.

The registry build also writes the release's version and SHA-256 into the `skills` map of `declarations.json`. Once the landing deploy publishes it, every running Biorouter that installed the skill from BAAM updates it at its next check, at most a day later, unless the person changed their copy or stopped its updates ([Automatic updates for BAAM skills](skill-updates.md)). Never re-tag or replace a published asset in place: a digest that stops matching is held as waiting, and after seven days it is reported to every person who has the skill as a failure.

### Add an extension or a skill

Add the card, then the row (for a skill, in biorouter-skills, then sync). The package carries its own icon ([Package icons](package-icons.md)); fetch it into the mirror as in the release steps above. Write its provenance record in the same change: for an extension, `source` and `contributors` in its row; for a skill, the same in biorouter-skills, with a `LICENSE-UPSTREAM` for any copied material. [Provenance and credits](provenance.md) has the steps. Then run `node landing/scripts/write-credits.mjs` (for a skill, the sync runs it), which gives the new card its credit line. Give it a job that no active item owns. If the check reports a look-alike, either merge the two or write a `distinct_from` boundary that says what each one does that the other does not. A private extension also needs an entry in `EXPECTED_PRIVATE_EXTENSIONS` in `landing/scripts/build-registry.mjs`, which is security code and needs a person's review.

A new private row is a reviewed landing change, and its `EXPECTED_PRIVATE_EXTENSIONS` entry stays a reviewed entry. Whether it also waits for an app release is what `--released-private` decides:

- Until now, yes. The check passes only when the release pinned in `RELEASED_PRIVATE` compiled the row's key into `registry_private.rs`.
- An app release that records a row's tier in its install receipt reads a private row's tier from the registry before the download and keeps it, so it needs no compiled key. `RECORDS_TIER_AT_INSTALL_SINCE` in `check-catalog.mjs` names the first such release. It is unset until that release ships. Once the pin is at or above it, a new private row needs no app release, and the check still verifies that the pin is a published stable release at its pinned commit.
- `registry_private.rs` stays the compiled floor for every row a release already shipped.
- Apps older than that first release fail open for a private row they did not compile once the pin advances. This is an accepted risk; see [Privacy tiers, accepted risks](../security/privacy-tiers.md#104-accepted-risks-stated-plainly).

An app listing can be approved separately from a full skills catalog update. In that case, `landing/catalog/app-skill-addition.json` pins each approved active row by id, upstream commit, version and release SHA-256:

```json
{
  "format": 2,
  "additions": [
    { "id": "example-skill", "commit": "<40 hex>", "version": "1.0.0", "sha256": "<64 hex>" }
  ]
}
```

When no addition is pinned the file is absent, because an empty list is refused. Run sync with `--commit` set to the existing base `source_commit`. The mirror keeps its base pin and appends the approved rows in the order the file lists them, each copied from `catalog.json` at its own commit, and each row's credit links point at that commit. `check-catalog.mjs --skills-repo` and `--remote` read `catalog.json` once at every pinned commit. The file is refused when it lists no addition, pins an id twice or carries any other key. The check compares a pin with its row, not with the release asset, so pin only a row whose published asset has that SHA-256. Remove an addition when deliberately advancing to a base that already includes its row.

### Merge or retire an item

1. Cut its final release (a sunset that still works and names its replacement, or a tombstone with one status tool), a minor version bump.
2. Set its row's `status` to `superseded_by:<id>` or `retired` (with `retired.reason` and `retired.use_instead`), and `source.content_moved_to` to where its content went (the target id or a path inside it, or null when nothing took it over). The row keeps the provenance of its last real content. For a merge, add the old id, old display name and old bundled skill names to the target's `aliases`, and say "Replaces <old name>" on the target card (for a skill, add the old id to the target card's `data-tags`).
   A merged **bundle component** carries no `aliases` and its row is never removed: it keeps `superseded_by:<bundle>/<component name>` (or a whole item), and its folder keeps the generated redirect stub rather than being deleted. The stub is what the app reads to carry a choice saved under the old name to its replacement ([the skill catalog](skill-catalog.md#superseded-and-retired-names)).
3. Remove its card and its `baam-details.js` entry, and add one `<li data-moved-id data-moved-kind data-moved-to data-moved-name data-moved-to-name>` line to the Moved and retired list. A search for the old id or name then shows where it went.
4. Never delete its releases: installed copies and older app builds still resolve them.

For a skill, the `skills` map then carries the new status. A running Biorouter keeps a retired skill installed and working and stops updating it; it switches a superseded skill once to its replacement, carrying every choice saved under the old name, and only after checking that the published stub release names that replacement ([Superseded and retired skills](skill-updates.md#superseded-and-retired-skills)).

### Hold a skill back from the app marketplace

`landing/catalog/app-holds.json` (`{"format": 1, "held": [{"id", "reason", "review"}]}`) keeps a skill that biorouter-skills still lists off the app's marketplace. `sync-skill-catalog.mjs` leaves a held id out of `skills.json`, so the registry, the credits and the card checks never see it, and the mirror comparison removes the same ids from upstream before it compares. The skill keeps its published ZIP and its upstream row.

The file is refused when an id appears twice, is not a skill id, or lacks a reason. A held id that upstream `catalog.json` does not list is refused too: by the sync, and by `check-catalog.mjs --skills-repo` and `--remote` as the failure `mirror` `hold:<id>`. Without that, a typo or a skill renamed upstream would hold nothing, and the skill would reappear on the next sync with every comparison still passing. A plain `check-catalog.mjs` run reads no upstream, so it cannot see a hold that was deleted; the landing deploy's `--remote` run does. The mirror is re-serialised with `JSON.stringify` while a hold exists, so a change to the formatting of upstream `catalog.json` fails the comparison until the next sync.

To lift a hold, delete its entry and run `sync-skill-catalog.mjs` again. The matching required job in `jobs.json` keeps its owner id and a `planned` note; rule G1 ignores `planned` once an active owner exists, so the stale note is harmless but worth removing.

### Rename an extension id

An extension's id is the prefix of its tools, its config key and its install folder, so renaming it is a Biorouter change first and a BAAM change later. [Extension id renames](extension-renames.md) explains the whole mechanism; the steps are:

1. Add the rename to `crates/biorouter/src/config/extension_renames.json` (`from`, `to` and a `note` saying who approved it) and the same pair to `EXTENSION_RENAMES` in `ui/desktop/src/utils/extensionRenames.ts`. Never remove a row, and never chain: an id renamed twice goes straight to its newest id.
2. For a private extension, add the new id to `EXPECTED_PRIVATE_EXTENSIONS` in `landing/scripts/build-registry.mjs` with the affiliation the old id has, and keep the old id. The generator emits the new id from the map. This is security code and needs a person's review.
3. On the row whose id or `manifest_name` is the old id, set `renamed_locally_to` to the new id and add the new id to `aliases`. Change nothing else: the id, status and release stay, and `registry.json`, its desktop fallback and `landing/baam.html` do not change, because a client older than the rename reads the live registry and cannot install a bundle under the new name safely.
4. Run `node landing/scripts/build-registry.mjs --check` and the check above.
5. Move BAAM to the new id in a later pull request, once a release carrying the rename has shipped, the extension's repository publishes a bundle under the new name, and the owner judges older clients rare. The post-1.94.7 switch did this for 25 of the 26 ids, as follows.

**What a switch changes, per renamed id.** The old row keeps its id, release pin and history and becomes `superseded_by:<new id>` (its `renamed_locally_to` and the new id in `aliases` stay, because the rename rule holds a superseded row too). A new active row carries the approved id and display name, the new repository, the old id and the old row's bundled-skill names in `aliases`, the old row's release tuple and `manifest_name` set to the new id, and its summary ends with "Replaces <old display name>." for rule D4. On the page the card gets `data-registry-id` and `data-extension-name` set to the new id, the new name and repository, and one Moved and retired line is added. `landing/baam-details.js` moves its key, `jobs.json` moves a job owner if the old id held one, and `node landing/scripts/build-registry.mjs` regenerates the registry, its desktop fallback and the credits. An earlier supersession (`ncbiagent`, `clinicalvariantagent`, `singlecellomicsagent`, `structuredpapersearchagent`) is retargeted straight to the new active id, with no chain.

**The bundle stays the legacy one until a named bundle ships.** A bundle on a repository's `releases/latest` must keep the legacy file name, or a client that does not know the rename installs the wrong file. So a switched row keeps its legacy `release.asset` (for example `cdwagent.brxt`), and the registry entry's `filename` and download link say so while its `id` and `extension_name` are the new id. A current client accepts that pairing, because it compares the manifest name with the registry name through the rename map. The row's `manifest_name` is the id a current client shows, not the name inside the bundle on `releases/latest`. When a named bundle is published on a never-latest release, change `release` and `manifest_name` in the same pull request. `gptr` is the one switched row on a named bundle served from `releases/latest`: it installs `gptr.brxt` from gptr's own `v1.6.0` release, which is GitHub Latest ([Extension id renames](extension-renames.md#the-gptr-turn-on) says what that means for older installs).

**Repository names are `biorouter-<name>`** (owner ruling, 2026-12-02). Every BAAM extension repository is lowercase, words split by hyphens, with the host first, as in `biorouter-playwright` and `biorouter-ucsf-cdw`; `Broccolito/gptr` is the R package itself and `Broccolito/folklore-mcp` is an upstream fork, so both keep their names. GitHub redirects every old name, so installed bundles whose manifest names an old repository still update. A row's `repository` is the new name and so are the card's links, while the row's id, display name and legacy bundle file name are unchanged. The renamed repositories also carry patch releases whose bundled README uses the display name; those releases are the rows' current tag and SHA-256. Never create a repository at an old name, because that ends its redirect.

**Held rows.** A row whose approved id collides with an existing name under rule D2 cannot switch until the owner decides. `chemoinformaticsagent` is held: its approved id `chemoinformatics` is also the id of the `chemoinformatics` skill, and D2 refuses one name in both catalogs without a boundary between two different ids.

## Related documentation

- [Provenance and credits](provenance.md)
- [Package icons](package-icons.md)
- [The BRXT adapter kit](brxt-adapter-kit.md)
- [Installing an extension, and where its credentials go](installing-an-extension.md)
- [Extension id renames](extension-renames.md)
- [Skill packages](skill-packages.md)
- [The skill catalog](skill-catalog.md)
- [Automatic updates for BAAM skills](skill-updates.md)
- `landing/README.md` and `landing/scripts/build-registry.mjs`
- `README.md` of BaranziniLab/biorouter-skills, sections "The catalog" and "Provenance and credits"
