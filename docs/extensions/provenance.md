# Provenance and credits

> **What this is.** How every BAAM skill and extension records what it borrowed and who made it, how that one record becomes every credit line people read, where each piece lives, and the checks that hold them together.
> **Status:** Current. The rule dates from 2026-11-27, and both BAAM catalogs record it in format 2. Each skill folder's `PROVENANCE.md` and each extension repository's README section arrive with that item's next release. PV16 checks the extension repositories when asked (`--remote-repos`), and PV17 holds an adapter's bundle to its record from BRXT adapter kit 1.1.0.
> **Audience:** anyone who adds, updates or reviews a BAAM skill or extension, and anyone who brings outside material into one.

The rule: every skill and extension says what it borrowed (text, code, data or ideas), from whom and under which licence, and credits the people behind that work. An item made entirely by the lab says "Made by the Baranzini Lab (Wanjun Gu, UCSF)." Every item says "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF." People can see all of it on BAAM (the Biorouter AI Agent Marketplace, `landing/baam.html`), and the repositories document it.

Five principles follow from the rule:

- **One record per item, written once.** The catalog row is the source of truth. Every line and file a person reads is generated from it, and a `--check` fails when a generated copy differs.
- **Originality first.** The first words a person reads say whose work it is: "Made by", "Adapted from", "From", "Runs" or "Bridges to".
- **Credit is broader than licence.** Ideas, papers, datasets and services are credited even where no licence asks for it. Licence files are owed only where material is redistributed.
- **Never guessed.** A name is credited only as the source itself publishes it: its licence holder, its `CITATION.cff`, its README's author list, the commit authors of the files taken. Where the licence names no holder, the record says so and credits the publisher.
- **Short where it is seen, complete one click away.** One line on a card; the full record in the opened detail panel and in the item's own files.

## The four origins

Every row has one of four origins. It describes the item as it ships now. Ask the questions in order; the first yes decides.

| Question | Origin | Example from today's records |
| --- | --- | --- |
| Is the main content or the main job outside work kept largely as published? | third-party | `superpowers`: "From superpowers by Jesse Vincent (MIT), packaged for Biorouter by the Baranzini Lab." BioMCPAgent: "Runs BioMCP 0.9.3 by Ian Maurer (MIT); extension by the Baranzini Lab." IDCAgent: "Bridges to IDC MCP server by Imaging Data Commons; extension by the Baranzini Lab." |
| Does it contain outside text, code or data, changed for Biorouter? | adapted | `replication-package-audit`: "Adapted from medsci-skills by Aperivue (MIT) and 9 more." |
| Was it written here, with no outside text, code or close paraphrase, but does its current design, structure, method or scope follow named outside work? | ideas-derived | `empirical-research-router`: "Made by the Baranzini Lab (Wanjun Gu, UCSF), with ideas from Auto-Empirical Research Skills (Bryce Wang, CoPaper.AI)." |
| None of the above. | in-house | CDWAgent and `scientific-research`: "Made by the Baranzini Lab (Wanjun Gu, UCSF)." |

How each question is answered:

- **Third-party, for a skill:** at least 90% of the item's lines that derive from a source are unchanged, and lines written for Biorouter are under 10% of the item, by a body diff against the source at its pinned commit (front matter removed, whitespace collapsed). A person confirms every row the diff classifies. `superpowers` keeps 6,454 of the 6,504 lines it takes from its source, and Biorouter wrote 41 more.
- **Third-party, for an extension:** an outside program does the main job and its tool list is the program's own; the lab's part is the launcher, the policy and the packaging. Its line reads "Runs" when the extension bundles or launches the program, and "Bridges to" when the program is a service its publisher hosts and the extension forwards calls to it. A program the package manager installs and the extension then runs is recorded as both `dependency` and `launched`, as BioMCPAgent's is; `dependency` alone never leads a line.
- **Adapted:** a close paraphrase counts as text. Open Computer Use Agent is adapted because it ships Open Computer Use changed by local patches.
- **What never changes the origin:** libraries an item depends on, services it calls, data it reads and tools or methods it teaches are credited in the record and leave the origin alone. A source the lab owns (`owner: "lab"`) is not outside work, so taking from it never moves an item out of in-house: Broccolito/gptr behind GptrAgent and `high-performance-r`, and BaranziniLab/UCSFHPCAgent behind `ucsf-hpc`.
- **Earlier versions:** a source that shaped only an earlier version is recorded with `applies_to: "earlier"` and shown under "Earlier versions". It never changes today's origin. IDCAgent and MarkItDownAgent carry such an entry.

## The record

The row's `source` and `contributors` hold the record, in the same shape in both catalogs. A catalog in this shape says `"format": 2` at its top. The fields:

| Field | What it holds |
| --- | --- |
| `source.origin` | `in-house`, `ideas-derived`, `adapted` or `third-party`. |
| `source.upstreams[]` | Every source whose material the item contains or runs: `kind` (`repository`, `package`, `program`, `guideline`, `paper`), `repo` or `url` (or a bare `doi` for a publication), `display`, `name` (a package's own name when neither `display` nor the repository's name is it: `mcp` for the MCP Python SDK, whose repository is `python-sdk`), `path`, `commit` or `version`, `licence`, `copyright` (the verbatim line from the source's licence, or null), `copyright_note`, `credit`, `people`, `use`, `what`, `files`, `via`, `upstream_notice`, `owner` (`external` or `lab`), `taken` and `cite`. |
| `source.ideas_from[]` | Outside work the item follows without copying it: `kind`, `name`, `url` or `cite`, `credit`, `people`, `what` (what was followed), `evidence` (how the absence of copied text was established, such as a count of shared six-word runs) and `applies_to` (`current` or `earlier`). Only `current` entries make an item ideas-derived. |
| `source.data_and_services[]` | Data the item reads and services it calls: `kind` (`dataset` or `service`), `name`, `url`, `terms`, `credit`, `cite` where the provider asks for one, and `how` it is used. BioMCPAgent lists eleven. |
| `source.references[]` | Optional: tools and methods a skill teaches, or the lab's own work an item is designed around, each with a `name` and a `url` or `cite`. It credits and never changes the origin. CDWAgent lists MedCP and UCSFOMOPAgent here. |
| `source.refused_sources[]` | Sources considered and left out, with a `repo` or `url` and the `reason`. They stay in the catalog and never reach the page. |
| `source.changes` | What Biorouter changed. Required for adapted and third-party rows ("Packaging only" when that is all). |
| `source.content_moved_to` | On a merged or retired row only: where its content lives now (an item id, `builtin:<name>`, a `<bundle>/<folder>` path, or null). The row keeps the provenance of its last real content. |
| `source.built_with` | Extensions only: the kit or template a release was built with, such as `brxt-adapter-kit 1.0.1`. |
| `contributors[]` | The people who made the Biorouter side, each `{ name, affiliation, role }`. Every row has at least one. Co-authors come from the item's own README or `pyproject.toml`; CDWAgent names Gianmarco Bellucci and Wanjun Gu. |
| `components` | Bundles only: a component may carry its own `origin`, `licence` and `sources` (indexes into the row's upstreams), and `written_for_biorouter` for files written here inside a copied component. |
| `history[]` | Each entry may add `origin` and `licence`, so a row records that a version had another origin. |

`use` says how a source reaches the item. It decides which sources set the origin, which owe licence files, and which source a line leads with:

| `use` | Meaning | What follows |
| --- | --- | --- |
| `text`, `code`, `data` | Copied into the item. | Sets the origin (adapted or third-party); licence text and copyright line ship with the item. |
| `bundled` | A program shipped unchanged in the bundle. | Licence text ships; leads a "Runs" line. |
| `bundled-modified` | A program or its source shipped changed. | Sets the origin; licence text ships; leads a "Runs" line. |
| `dependency` | Installed by the package manager, and imported directly by code the extension ships (below). | Credited; nothing is redistributed. |
| `launched` | Fetched and run at run time, such as an `npx` package. | Credited; leads a "Runs" line. |
| `hosted` | Run by its publisher on its own servers; the extension forwards calls to it. | Extensions only; leads a "Bridges to" line when nothing else is run. |

A source's own sources are separate upstreams joined by `via` (Open Computer Use contains Cua Driver and yabai), each with its own licence and credit.

### What counts as a dependency

An extension's row records a `dependency` upstream for every Python distribution that code the extension ships imports directly at run time: its own modules and a kit it vendors, through an `import x` or `from x import y` statement anywhere in a module, a function body included. That holds whether or not `pyproject.toml` declares the package. Every kit adapter imports the MCP Python SDK (`mcp.types`) through the BRXT adapter kit, and fastmcp installs it, so every kit row lists it although no adapter declares it; CDWAgent and UCSFOMOPAgent import `mcp.types` themselves, IDCAgent imports `httpx2` and the Folklore bridge `httpx`.

It is not recorded for:

- a package that only arrives as another one's dependency and that no shipped module imports, even when `pyproject.toml` names it to pin its version or to raise a floor: certifi in the Folklore bridge, cryptography in CDWAgent, UCSFOMOPAgent and SPOKEAgent, and the MCP Python SDK in the Folklore bridge, which imports only fastmcp and httpx;
- a package only a script outside the shipped code, a test or a build step imports (openpyxl in CDWAgent's data dictionary script).

The rule is about the Python packages an extension's code imports. A program the extension launches is recorded as `launched`, and also as `dependency` when the package manager installs it (BioMCPAgent's `biomcp-cli`); a launched program's own packages may be recorded as further upstreams it reaches them `via` (PlaywrightAgent's Playwright, which Playwright MCP depends on); and a program the person installs and the extension talks to is recorded as its row describes (GptrAgent's gptr).

The import name and the distribution name can differ (`rowan` comes from `rowan-python`, `lamindb_setup` from `lamindb-setup`), so the row names the distribution, and the BRXT adapter kit's import map lists every pair the active repositories use ([The BRXT adapter kit](brxt-adapter-kit.md#what-counts-as-a-dependency)). The kit enforces the rule for an adapter (PV17); a repository the kit does not render follows it by hand, and its reviewer checks the imports against that map.

## The generated lines

The card line and the sentence a full record opens with come from `creditLine(row)` and `originSentence(row)` in `landing/scripts/lib/catalog-rules.mjs`, a file both repositories share, so the page, the skills repository and the app print the same words.

| Origin | Card line | Origin sentence of the full record |
| --- | --- | --- |
| in-house | Made by the Baranzini Lab (Wanjun Gu, UCSF). | Original work of the Baranzini Lab. |
| ideas-derived | Made by the Baranzini Lab (Wanjun Gu, UCSF), with ideas from {name} ({credit}). | Written by the Baranzini Lab. The sources below shaped its design; none of their text or code is included. |
| adapted | Adapted from {name} by {credit} ({licence}). | Includes text or code from the sources below, changed for Biorouter. Their licences and copyright lines ship with it. |
| third-party skill | From {name} by {credit} ({licence}), packaged for Biorouter by the Baranzini Lab. | The sources below, kept largely as published and packaged for Biorouter. Their licences and copyright lines ship with it. |
| third-party extension | Runs {name} {version} by {credit} ({licence}); extension by the Baranzini Lab. | The program below does the work; the Baranzini Lab wrote the extension around it. |
| third-party extension that forwards to a hosted service | Bridges to {name} by {credit}; extension by the Baranzini Lab. | The service below, run by its publisher, does the work; the Baranzini Lab wrote the extension that forwards calls to it. |

- **The lead source** is the first outside source in record order of the kind the origin names: for an adapted item, one it copies from; for a third-party item, one it is made of, runs or forwards calls to; for an ideas-derived item, its first current idea. For an extension, a program it runs comes before one it forwards calls to. Entries that name one repository count as one source, with all of its licences.
- **More than one source:** the line names the lead source and adds "and N more" ("Adapted from medsci-skills by Aperivue (MIT) and 9 more.").
- **At most 120 characters** (`CREDIT_LINE_MAX`). When a line passes it, the "and N more" tail is dropped first; a line still too long fails PV13, and the fix is a shorter `display` for the source. The longest line today is 117 characters.
- **Co-authors** of an in-house item are not on the card; the fixed line stays, and the full record's People line names them.
- **The ideas-derived credit** in parentheses appears only when it differs from the source's name.

The curator line, "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF." (`CURATED_BY`), is never on a card. It appears once at the end of each BAAM shelf (Extensions, Workflows and Skills), once in the BAAM footer, in every opened extension or skill panel, at the end of every full record, and, from each item's next release, in its skills' front matter. In the app it is in every credit InfoTip and beside every credit line, except on the Contexts rows (Biorouter's built-in skills), whose InfoTips already hold two sentences: that shelf names the curator once, in its section header's InfoTip ("In the app", below).

A copyright line for the lab's own work reads `Copyright <year> Baranzini Lab, University of California, San Francisco` (`labCopyrightLine`). PV13 flags a curator line, a "Made by the Baranzini Lab" line or a lab copyright line written any other way in a skill's files.

## Where each piece lives

| Piece | Skills | Extensions |
| --- | --- | --- |
| Source of truth | The row in `catalog.json` of BaranziniLab/biorouter-skills, mirrored byte for byte into `landing/catalog/skills.json` | The row in `landing/catalog/extensions.json` |
| Published for the page and the app | `landing/credits.json` and its app copy `ui/desktop/src/components/baam/credits.fallback.json` | the same two files |
| Card line | `<p class="item-credit">`, the next element after the card's description in `landing/baam.html`, so it shows without JavaScript and in the page source | the same, on every extension card |
| Shelf and footer lines | `<p class="shelf-curator">`, the last element of each shelf, and `<span class="foot-curator">` in the footer's brand column | the same |
| Panel row | "Provenance and credits", in every opened skill panel | the same, in every opened extension panel |
| Full record | `PROVENANCE.md` in the item's folder, generated by `scripts/render-readme.mjs`; `code-simplifier` and `playground` carry one, and the others arrive with each item's next release. Until then, the "Provenance and credits" section of the biorouter-skills README. | A `## Provenance and credits` section in the extension repository's README: rendered by the BRXT adapter kit (1.1.0) for an adapter, written in the same format for the rest (below); each arrives with the repository's next update |
| Licence texts | `LICENSE-UPSTREAM`, the row's `notice_file`: a per-file list, then each source's copyright line, notice paragraph and full licence text | `NOTICE` in the repository, naming every component (each upstream it copies text, code or data from, bundles, launches or depends on) with its copyright and licence; it arrives complete with each repository's next update |
| Biorouter's own licence | The archive builder adds the repository's `LICENSE` as `<id>/LICENSE`, from each item's next release | `LICENSE` in the repository |
| Machine-readable copy | `metadata.origin`, `metadata.credit` and `metadata.curated_by` in every `SKILL.md`, written by `render-readme.mjs` from each item's next release; Biorouter's own built-in skills carry them already | `credits` in `manifest.json` (`origin`, `line`, `curated_by`), written by the BRXT adapter kit from 1.1.0; optional elsewhere, and PV16 compares it when present |

**The machine-readable copy is also the BAAM marker.** Biorouter's skill update engine adopts a BAAM copy installed before receipts existed only when every `SKILL.md` in it carries a plain `metadata.version` and an `in-house`, `ideas-derived`, `adapted` or `third-party` `metadata.origin`, with `metadata.curated_by`, when present, exactly the generated curator line, all agreeing on one version, and its `PROVENANCE.md`, when present, is the generated one (its first line `# Provenance and credits: <id>`, and the generator's note). So these lines are load-bearing for updates as well as credits: a release whose generator stops writing them, or writes a different curator line, leaves its earlier installs without a receipt unadopted rather than updated. A folder a person wrote carries none of them and is never touched. See [Automatic updates for BAAM skills](skill-updates.md#skills-installed-before-receipts).

`landing/registry.json` does not change: every daemon since v1.90.0 parses registry v2 with `deny_unknown_fields` (`crates/biorouter/src/marketplace.rs`), so a new field would make it fall back to a stale copy. Credits travel beside it.

### The credits file

`landing/credits.json` (version 1) has one entry for every row of both catalogs, active or not, keyed by the registry id. `build-registry.mjs` writes it and its app copy, byte for byte the same, in the same locked step as `registry.json`, and its `--check` compares both. The contract is `landing/scripts/lib/credits.mjs`. The app reads both: the daemon the published file, the interface its copy when the daemon cannot answer ("In the app", below).

```json
{
  "version": 1,
  "source": "https://biorouter.ucsf.edu/baam",
  "curated_by": "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.",
  "made_by_lab": "Made by the Baranzini Lab (Wanjun Gu, UCSF).",
  "skills_commit": "<the mirror's source_commit>",
  "extensions": { "<id>": "<entry>" },
  "skills": { "<id>": "<entry>" }
}
```

An entry holds `status`, `origin`, `line` (the card line), `summary` (the origin sentence), `licence`, `sources`, `ideas` (the current ones), `data_and_services`, `people`, `written_for_biorouter` (a bundle's components written here), `earlier` (versions with another origin, and ideas that shaped only an earlier version), `moved_to`, `licence_files` and `record`.

- `licence_files` links a skill's `LICENSE-UPSTREAM` at the mirrored commit (or the skills repository's `LICENSE` when the row has no notice file), and an extension's `NOTICE` at its release tag (at the repository root, or in the folder the extension is built from when `EXTENSION_NOTICE_PATHS` in `landing/scripts/lib/credits.mjs` names one: gptr's is `mcp-bridge/NOTICE` in the gptr repository, under both its ids).
- `record` links the skills README section `#provenance-and-credits` at the mirrored commit. It is null for extensions until their repositories carry the generated section.
- Every `url` in an entry is an http(s) address or null. A reader allows unknown fields and checks `version`.

### The panel row

`landing/baam.js` builds the "Provenance and credits" row of an opened panel from `credits.json`, with text nodes only: no value from a record ever passes through `innerHTML`, and a link is made only from an http(s) address. The row holds the origin sentence; up to three sources (or ideas), each with its name, version or short commit, licence, what was used and the credit, behind "Show all N sources" when there are more; what it builds on or the ideas it follows; a bundle's components written for Biorouter; the data and services, and the earlier versions, each folded; the People line; the curator line; and the links "Licence files" and, for skills, "Full record". When `credits.json` fails to load, the row shows the card's line and the curator line.

Search does not read credit text: a search for a source's name finds no card that names it only in its credit line.

### The extension repository's section and NOTICE

The BRXT adapter kit renders both from the adapter's spec (see [The BRXT adapter kit](brxt-adapter-kit.md#provenance)); every other extension repository writes them by hand in the same shape.

The README section starts with the line `## Provenance and credits` and runs to the next first or second level heading, so its own subheadings are `###`. In order:

1. The credit line, exactly as `landing/credits.json` publishes it for the row, on a line of its own. Markdown escapes are allowed (`fixture\*lib` reads as `fixture*lib`); wrapping the line is not.
2. The origin sentence (the entry's `summary`), and for a moved or retired row the sentence "Its content now lives in <id>."
3. `### Sources`: one table row per upstream in record order, with the columns Source (linked to its http(s) address), Version or commit (`version X`, `commit abcdef1`, or `DOI ...` for a publication), Licence, Credit and people (`credit; people: A, B`) and Use and what (the uses in words, then the `what`, then the source's own sources when `via` names them). Then "Changes for Biorouter: ..." when the row has `changes`.
4. `### Ideas` for the current `ideas_from` entries; `### Data and services` (Data or service, Kind, Provider, Terms, How it is used, Citation); `### References`; `### Earlier versions` for the ideas that shaped only an earlier version. Each appears only when the row has entries for it.
5. `### Contributors`: one line per contributor, `- Name, Affiliation: role`.
6. Where the licences are, then the curator line, "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.", on a line of its own.

`NOTICE` opens with the extension's name, the lab's copyright line (`Copyright <year> Baranzini Lab, University of California, San Francisco`) and its licence, then lists under "Components" every upstream the row records with any use but `hosted`: text, code or data it copies, a component it bundles with or without changes, a program it launches and a package it depends on (every distribution its shipped code imports directly, as "What counts as a dependency" sets out). A hosted service runs on its publisher's servers, so nothing of it ships and the README credits it instead. Each component is an entry: a line `* <name>, <version X or commit abcdef1>, <uses in words>`, then, up to the next blank line, its address, its copyright line as the row records it, `Licence: <id>`, its credit and its `what`. Material that ships (copied text, code or data, and bundled components) also ships what its licence asks for (the table below), for example its full licence text under `licenses/<name>/`; the adapter kit writes no such folder, so a kit adapter carries none of it.

## Licence files by licence

| How the source is used | Licence | What ships with the item |
| --- | --- | --- |
| text, code, data, bundled, bundled-modified | MIT, ISC, BSD-2-Clause, BlueOak-1.0.0 | The verbatim copyright line and the licence text. |
| the same | BSD-3-Clause | As above, plus the non-endorsement sentence. |
| the same | Apache-2.0 | The licence text; the source's `NOTICE` verbatim when it has one (the row sets `upstream_notice`); a change notice in changed files. |
| the same | CC-BY-4.0 | The title, the author, the licence link and a statement of changes. |
| the same | CC0-1.0 | Nothing is required; it is credited anyway. |
| dependency, launched, hosted | any | Credit in the record; no licence text, since nothing is redistributed. |
| ideas only | any, including CC BY-SA, non-commercial and AGPL | Credit in `ideas_from`; no licence file, and no text, code, table or close paraphrase. |

Material that is copied or shipped may carry only MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, BlueOak-1.0.0, CC0-1.0 or CC-BY-4.0 (`ALLOWED_LICENCES`).

## The checks

The rules that read only rows are in `landing/scripts/lib/catalog-rules.mjs`, a verbatim copy of biorouter-skills `scripts/lib/catalog-rules.mjs`. The rules that read a skill's folder are in biorouter-skills `scripts/check-catalog.mjs`. The page and extension rules are in `landing/scripts/check-catalog.mjs`, which runs the row rules over the extension rows (biorouter-skills runs them over the skill rows).

| Rule | Where | What fails |
| --- | --- | --- |
| PV1 | rows | A row, active or not, without one of the four origins or the format 2 fields; a moved or retired row without `content_moved_to`. |
| PV2 | rows | An in-house row with an outside source it copies, or a current `ideas_from`. |
| PV3 | rows | An ideas-derived row without a current `ideas_from`, or with an outside source it copies. |
| PV4 | rows | An adapted row without an outside source it copies, or with an empty `changes`. |
| PV5 | rows | A third-party row without an outside source it copies, bundles, launches or forwards to, or with an empty `changes`. |
| PV6 | rows | A source without a `repo` or `url`, a `credit` and a `what`; a copied or bundled source without a commit or version, an allowed licence, and a copyright line or a `copyright_note`; an idea, data entry, reference or refused source that is incomplete. |
| PV7 | skill folders | A notice file missing a copied source's copyright line, a licence's full text, the BSD sentence, or an Apache source's `NOTICE`. |
| PV8 | rows and skill folders | A row licence that omits a copied source's licence, or Apache-2.0 for the lab's text; a component or front matter licence that differs from its own. |
| PV9 | skill folders | A folder whose `PROVENANCE.md`, or a moved row's stub, differs from the generator's. |
| PV10 | skill folders | A `SKILL.md` whose `metadata.origin`, `metadata.credit` or `metadata.curated_by` differs from the generated value. |
| PV11 | rows and skill folders | A bundle component with no lineage; a file written for Biorouter that its host does not list, or that is not in the folder. |
| PV12 | rows | A row with no contributor, or a contributor without a name or a role. |
| PV13 | rows and skill folders | A line over 120 characters; card text that carries credit; process wording in shown text; a fixed text written differently from its constant. |
| PV14 | the page | `landing/credits.json` or its app copy differing from the generator's output; an active row with no entry; a card whose credit line is missing, doubled, misplaced or different; a shelf or the footer without its one curator line, or a shelf line that is not the shelf's last element; a credit or curator element anywhere a card, shelf or footer does not hold it, a curator element on a card included; credit wording written by hand anywhere else on the page or in the panel text of `landing/baam-details.js`. Credit wording is PV13's phrases, the clause every "Runs" and "Bridges to" line ends with ("extension by the Baranzini Lab"), the clauses of the origin sentences that name the lab or Biorouter, and the lead of every generated line ("Runs BioMCP 0.9.3 by Ian Maurer (MIT)"). The page is read as a browser shows it: character references, no-break spaces, inline elements inside a word, and the attributes a browser shows or announces (`title`, `alt`, `aria-label`, `placeholder`, a meta description). |
| PV15 | extension rows | A third-party extension with no outside program it bundles, launches or forwards calls to, which its "Runs" or "Bridges to" line must name; an adapted or third-party row with no outside source it copies, bundles or launches; a bundled or launched source without a name, a version or commit, a licence, a credit and a `what`; a data or service entry without a name, an http(s) address and terms; a row that still carries `third_party`; an active row whose summary or card text carries credit wording PV13's shared phrases miss (an extension line, its lead, an origin sentence). |
| PV16 | extension repositories, opt-in | An active extension's repository whose `README.md` on the default branch is missing, has no `## Provenance and credits` section or two, or whose section has no line reading as the row's credit line or as the curator line; a `NOTICE` that is missing, or that has no entry for a component the row lists (every upstream but a hosted one), or whose entry for it lacks one of its licence ids on its `Licence:` line (ids compared whole) or its copyright line; a `NOTICE` or section whose copyright line for the lab's work is not the lab's (PV13's fixed text); a `manifest.json` that is not JSON or whose `credits` disagree with the row's origin, line or curator line. A missing `manifest.json`, or one with no `credits`, is a warning. |
| PV17 | adapter builds | An adapter whose `provenance.json` renders another README section, `NOTICE` or manifest `credits` than the repository holds, or that cannot be rendered; the refusal names the first line that differs. Also a record that lists no `dependency` upstream for a package `pyproject.toml` declares, for a distribution the vendored kit imports (fastmcp, httpx, mcp and pydantic) or for one the adapter's own modules import that the kit's import map names, one that bundles an outside component or copies material whose licence text would have to ship, and a copyright line that is not the lab's. A repository without `provenance.json` builds with a warning only when it carries nothing the kit renders from a record (the README section, manifest `credits`, the curator line in `NOTICE`); otherwise it is refused. |

Each rule in force has a mutant test that fails it. In this repository, run from the root after `source bin/activate-hermit`:

```bash
node landing/scripts/write-credits.mjs --check
node landing/scripts/build-registry.mjs --check
node landing/scripts/check-catalog.mjs
node landing/scripts/check-catalog.mjs --skills-repo <biorouter-skills checkout>
node landing/scripts/check-catalog.mjs --remote-repos
node --test landing/scripts/check-catalog.test.mjs
node --test landing/scripts/credits.test.mjs
node --test landing/scripts/build-registry.test.mjs
node --test landing/scripts/baam-credits.browser.test.mjs
(cd scripts/brxt-adapter-kit && uv run --frozen python -m unittest discover -s tests)
```

The kit's tests include PV17 and the credit line parity with `landing/credits.json`. The browser test needs `ui/desktop/node_modules` (`cd ui/desktop && npm ci`) and Playwright's Chromium. In biorouter-skills:

```bash
node scripts/check-catalog.mjs
node scripts/render-readme.mjs --check
node scripts/write-stubs.mjs --check
node --test scripts/
```

### PV16, the extension repositories

PV16 reads three files from each active extension's repository on GitHub: `README.md`, `NOTICE` and `manifest.json` on the default branch (`https://raw.githubusercontent.com/<repository>/HEAD/<file>`, in `mcp-bridge/` for gptr Agent, the folder `EXTENSION_NOTICE_PATHS` names). It reads each file as text and runs nothing from it: at most 1 MiB a file, 20 seconds a file, six requests at a time. It follows redirects itself, at most five for a file, and checks each new address before it sends anything there: one that is not https ends the read with an error, so no request ever goes to a plain http address. Run it from the repository root:

```bash
node landing/scripts/check-catalog.mjs --remote-repos          # PV16 and the local checks
node landing/scripts/check-catalog.mjs --remote --remote-repos # with the mirror comparison too
node landing/scripts/check-catalog.mjs --remote-repos --json   # the failures as JSON
```

It is opt-in because it depends on every active extension's repository: a run without `--remote-repos` makes no request for them, and the landing deploy's `--remote` run does not include it. Until each repository carries its section and complete `NOTICE` (from its next update), PV16 fails for it; that is the list of repositories still to update. The adapter kit's own tests hold the fixtures PV16 is tested on (`landing/scripts/fixtures/pv16/`) equal to what the kit's renderer writes, so a kit-rendered repository passes it. Two of the three fixture rows list sources the kit itself refuses (a bundled component, copied code and text); they stand for hand-made repositories, which also ship the licence texts PV16 does not read.

### PV17, adapter builds

`scripts/build_brxt.py`, which every kit adapter runs in its CI and its release, renders the adapter's `provenance.json` again and refuses a bundle whose README section, `NOTICE` or manifest `credits` differ, whose record leaves out a dependency (a package `pyproject.toml` declares, the MCP Python SDK and the other distributions the vendored kit imports, or a mapped distribution the adapter's own modules import), or whose `provenance.json` was deleted while what it renders stayed. [The BRXT adapter kit](brxt-adapter-kit.md#provenance) has the details.

A skill row whose folder files wait for its next release is listed in biorouter-skills `provenance-baseline.json`. Only rows that existed when the rules landed may be listed there; a row added later passes every rule.

## In the app

The app shows the same card line, word for word, on every row it draws for a BAAM item and for each of Biorouter's built-in skills. A row with room for one line holds it in an InfoTip with the curator line; a surface that shows it as a line puts the curator in an InfoTip beside it.

| Surface | What it shows | Code |
| --- | --- | --- |
| Browse skills and Browse extensions | An InfoTip on the name's line, after the meta: the line and the curator line. In Browse skills a press anywhere else on the row toggles its checkbox | `components/baam/MarketplaceDialog.tsx` |
| Browse extensions: the install dialog Add opens | The line at the top of the dialog, the curator in an InfoTip beside it, from the download through configuration; a line that loads late appears in place. A file added from disk shows none | `components/BrxtInstallModal.tsx`, `components/baam/BrowseExtensionsModal.tsx` |
| Settings, Skills: a skill row | An InfoTip after the name; "Show provenance" in its menu when the folder holds a `PROVENANCE.md`, which opens it in the side panel | `components/skills/SkillItem.tsx`, `SkillsView.tsx` |
| Settings, Skills: a package row | An InfoTip after the name, as on a skill row, with the row closed or open; "Show provenance" in its menu for the package's `PROVENANCE.md` | `components/skills/SkillsView.tsx` |
| Settings, Extensions: a row | An InfoTip after the badges: the line and the curator line | `components/settings/extensions/subcomponents/ExtensionItem.tsx` |
| The Configure dialog | The line under the name fields, the curator in an InfoTip | `components/settings/extensions/modal/ExtensionModal.tsx` |
| Settings, Chat, Contexts (the built-in skills) | The line as the second sentence of the row's InfoTip, read from the skill's own front matter. The curator line, which would be a third sentence there, is named once for the shelf as the second sentence of the section header's InfoTip | `components/settings/contexts/ContextsSection.tsx`, `components/settings/chat/copy.ts` |

Every surface asks the one formatter in `components/baam/credits.ts`, and every value reaches the page as text: an InfoTip's help or a text node, never markup, and no link is built from a credit value. Search does not read credit text, in the app as on the page.

### Where the app's credits come from

- **The daemon reads `credits.json`** (`crates/biorouter/src/marketplace_credits.rs`) through the registry's own fetcher and refresh rules: every load tries `https://biorouter.ucsf.edu/credits.json` (15 s, no redirects, at most 4 MiB); a valid file is kept as `<state>/marketplace/credits-last-good.json`; otherwise that copy; otherwise the copy compiled into the binary from `landing/credits.json`. An invalid live file never replaces the last good copy. `GET /marketplace/credits` answers with the curator line and, per registry id, the origin and the line, plus where they came from (`live`, `lastGood` or `embedded`).
- **The reader is tolerant.** It refuses a whole file only when it cannot use it: not JSON, too large, a `version` other than 1, no clean `curated_by`, or no `extensions` and `skills` maps. Unknown fields are ignored; an entry whose key is outside the registry's id grammar, or whose `line` is not one clean line of at most 512 bytes, is dropped and the rest are kept; an unknown origin is read as none. A clean line holds no control character and no invisible formatting character (the bidirectional marks, the zero-width run, the word joiners, the byte-order mark and the tag block); the daemon asks the workspace's one definition (`untrusted_text::is_invisible_formatting`) and the interface the renderer's (`stripHiddenCharacters`), and a line holding one is refused, never cleaned.
- **The interface asks the daemon once per window for ten minutes**, and when it cannot answer (a daemon older than the route, a failed request) reads `credits.fallback.json`, the copy bundled with the app, through the same rules. So a view never goes blank: it shows the last good, built-in or bundled lines, and an item with no line shows no glyph.
- **An installed skill's own front matter comes first.** The daemon reads `metadata.origin`, `metadata.credit` and `metadata.curated_by` from each `SKILL.md` (`crates/biorouter/src/agents/skill_credits.rs`) into the skill catalog (`CatalogSkill`, and for a package `CatalogBundle`, which carries the credit its members agree on), with the item's `PROVENANCE.md` path when it is a regular file. A skill whose front matter says nothing (every BAAM item until its next release) shows the catalog's line for its folder name or its name, matched exactly, but only in Biorouter's own skills root, where BAAM installs land, and for a package only when it records no source address (Browse installs from a downloaded file) or the BAAM release's (the model's install). A skill in Claude's, the agents', a project's or an extension's root that shares a BAAM id, or a package added from another repository, is somebody else's, and shows only what its own front matter says. The curator line is the file's own, else the catalog's for a BAAM item or a built-in skill; a person's own skill is not called curated by the lab.
- **An installed extension** shows the catalog's line for the registry entry its name resolves to, the lookup its privacy provenance sentence already uses.
- **Old versions.** An older daemon never asks for `credits.json`, and `registry.json` is unchanged, so nothing about the registry changes for it. An older interface never calls the route and ignores the new optional catalog fields.

### Biorouter's built-in skills

The skills compiled into Biorouter (`crates/biorouter/src/agents/builtin_skills/`, and `update-soul` in `crates/biorouter/src/knowledge/soul.rs`) state their origin, credit and curator in front matter, and a test holds every one to the form its origin calls for. Most are in-house, "Made by the Baranzini Lab (Wanjun Gu, UCSF).". `develop-biorouter-skill` is ideas-derived: its evaluation loop and description optimisation follow the skill-creator skill in anthropics/skills (Apache-2.0, Anthropic), and none of that skill's text is kept, as measured and recorded in Biorouter's `NOTICE`. The four office skills (`office-word`, `office-excel`, `office-powerpoint`, `office-pdf`) are adapted: some of their safety and editing rules are rewritten in Biorouter's words from outside skills, and no script, schema or asset is taken. Their front matter carries the credit line, and `NOTICE` names each source with its path, commit, licence and contributors, so the text the model reads carries no per-source detail. The knowledge skills teach OKF and BioOKF, which credits a method taught and does not change the origin.

## Adding or updating an item

### A skill

1. In biorouter-skills, write the row's `source` and `contributors` in `catalog.json` (`README.md` there, "Contributing a skill", has the steps): the origin by the four questions; each source with its `use`, `what`, `files`, commit, licence, credit and people; each idea with `what` and `evidence`; `changes`; and a role for each contributor.
2. For copied material, add `LICENSE-UPSTREAM` to the folder, as the table above asks, and name it in `notice_file`.
3. Run `node scripts/render-readme.mjs`, which writes the README tables, `NOTICE`, the item's `PROVENANCE.md` and its `SKILL.md` credit keys. Run the checks, then release the item.
4. In this repository, run the one command, with a commit that is already on GitHub. A new skill needs its card in `landing/baam.html` first, because the registry check refuses an active row with no card:

   ```bash
   node landing/scripts/sync-skill-catalog.mjs --skills-repo <biorouter-skills checkout> --commit <sha>
   ```

   It refuses a catalog that is not in format 2. It writes the mirror, copies `catalog-rules.mjs` from the same commit, then runs `write-credits.mjs` (every card line, the curator lines, and each skill card's `data-version` and `data-license`) and `build-registry.mjs` (the registry and the credits files), and stops at the first failure.
5. Run the checks above and commit every file it wrote.

### An extension

1. With its card in `landing/baam.html`, edit its row in `landing/catalog/extensions.json`: the origin by the four questions; each source with its `use`, version or commit, licence, copyright, credit, people and `what`; every service it calls and dataset it reads, with terms and a citation where one is asked for; its contributors; and for an adapter, `built_with`.
2. Run `node landing/scripts/write-credits.mjs`, which writes its card line.
3. Run `node landing/scripts/build-registry.mjs`, which writes the registry and the credits files.
4. Run the checks above.
5. In the extension's own repository, at its next update: for an adapter, copy the row's `source` and `contributors` into the kit spec's `provenance` key and render again (the kit writes the README section, `NOTICE`, manifest `credits` and `provenance.json`); for any other extension, write the README section and `NOTICE` in the format above. Then run `node landing/scripts/check-catalog.mjs --remote-repos` and check the row passes PV16.

[The BAAM catalog](baam-catalog.md) has the release steps for both.

## Bringing in outside material

Every outside source is adapted, used for ideas only, or refused, and the record says which.

- **Adapt.** Copy only under an allowed licence, from the source itself at a pinned commit, never from someone else's snapshot of it. Record the upstream with `use`, `what`, `files`, the commit, the credit and the people as the source publishes them, and ship the licence files. The item becomes adapted, or third-party when the body diff says so. Copying text into an in-house or ideas-derived item changes its origin in the same change; PV2 and PV3 fail otherwise.
- **Ideas only.** Any licence is fine, including CC BY-SA, non-commercial and AGPL, because nothing is copied: no text, code, table or close paraphrase. Record it in `ideas_from` with `what` (what was followed), `evidence` (how you established that no text was taken) and `applies_to: "current"`. The item becomes ideas-derived.
- **Refuse.** A source considered and left out, such as a vendor's copy of another project, non-commercial material or AGPL code, is recorded in `source.refused_sources` with its `repo` or `url` and the reason. It stays in the catalog and never reaches the page.
- **Sources of sources.** When a source adapts another one, record both, joined by `via`, each with its own licence and credit, rather than describing the chain in prose.

## Credits and install provenance

Biorouter uses the word provenance for two different things, so the code keeps them apart.

| Aspect | Credits (this page) | Install provenance |
| --- | --- | --- |
| The question | Whose work is in this item? | Which registry entry did this installed extension come from? |
| Where it lives | The catalog rows, `landing/credits.json` and its app copy | `extension-provenance.json` in the person's config folder, written when a `.brxt` is installed |
| What it holds | Origins, sources, licences, people, the generated lines | The registry id, the download URL, the bundle's SHA-256 and the time it was recorded, keyed by the config entry's name |
| Who reads it | BAAM's cards and detail panels; the app's Browse dialogs, Skills page and Extensions page (`crates/biorouter/src/marketplace_credits.rs`, `ui/desktop/src/components/baam/credits.ts`) | The privacy tier: `classify_extension` (`crates/biorouter/src/privacy/extensions.rs`) re-derives an installed extension's tier and affiliation from the registry by the id the store records (`crates/biorouter/src/privacy/provenance.rs`) |

People read "Provenance and credits". Code, routes and the published file say `credits`, so a credits change never reaches the privacy code and a privacy change never reaches the credit lines.

## Related documentation

- [Automatic updates for BAAM skills](skill-updates.md): the update engine that reads the marker lines above
- [The BAAM catalog](baam-catalog.md): the catalog files, every check that compares them with the page, and the release, add, merge and retire steps.
- [The BRXT adapter kit](brxt-adapter-kit.md): how an adapter's record relates to the kit it is built with.
- [Installing an extension, and where its credentials go](installing-an-extension.md): how a `.brxt` install works on each surface.
- [Privacy tiers](../security/privacy-tiers.md): the install provenance record and the tier it re-derives.
- `README.md` of BaranziniLab/biorouter-skills, sections "The catalog", "Contributing a skill" and "Provenance and credits".
