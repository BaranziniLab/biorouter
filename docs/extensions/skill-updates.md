# Automatic updates for skills installed from BAAM

> **What this is.** How Biorouter keeps the skills a person installed from BAAM current: the receipt that marks a folder as BAAM's, when the daemon checks, what it compares, how an update is applied and undone, what happens to a skill the person changed, and what every surface shows.
> **Status:** Current. The receipt, the engine in `crates/biorouter/src/agents/skill_package/update.rs`, the daemon's schedule (`crates/biorouter-server/src/skill_updates.rs`), the `/skills/updates/*` routes, `biorouter skill update`, the agent's `checkSkillUpdates` and `updateSkills`, the Skills page and the served page are shipped.
> **Audience:** contributors working on skills, BAAM or the served page, and anyone asking why a skill changed under them or did not.

## The rule in brief

A skill installed from BAAM updates by itself, the way an extension does. Skills a person wrote, imported from anywhere else, or that live in another agent's folder are never touched.

- **Identity is a receipt.** A BAAM install writes `.biorouter-receipt.json` into the install folder, naming the registry id, the pinned release address, the archive's SHA-256 and the digest of every file it wrote. A folder without a valid receipt is not BAAM's, with one narrow exception for copies installed before receipts existed ([Adoption](#skills-installed-before-receipts)).
- **The digest decides, the version only blocks downgrades.** BAAM publishes each skill's release digest in `declarations.json`. A folder whose receipt names that digest is up to date. Any other digest is an update, unless the published version is older than the installed one.
- **A person's changes are never overwritten automatically.** A folder whose files differ from its receipt is held, and the person is told once, with **Update** (their copy is kept as a backup) and **Keep my version**.
- **Every replace keeps a backup**, and **Restore previous version** puts it back whole.
- **Nothing announces a successful update.** Only what needs the person, and failures, are said, once per surface.

## The receipt

`.biorouter-receipt.json`, format 1, sits at the root of the install folder: the bundle folder for a bundle, the skill's own folder for a single skill or for a component a person installed as its own skill.

| Field | What it holds |
|---|---|
| `source` | Always `baam`. |
| `installId` | The folder's name. A receipt in any other folder is not valid. |
| `registryId` | The BAAM id. For a component, the bundle's id. |
| `shape`, `component`, `selection` | `bundle`, `single` or `component`; for a component, its name and the install choice (`all`, or `chosen` with the release's component list), so an update can tell a component the bundle added from one the person removed. |
| `download` | The pinned address, `https://github.com/BaranziniLab/biorouter-skills/releases/download/skill-<id>/<id>.zip`. The reader derives it again and refuses any other value. |
| `archiveSha256`, `declaredVersion` | The archive's digest, and the version BAAM declared for it when the install could check (null in the short window before BAAM's listing is redeployed). |
| `skillVersions`, `files` | Each `SKILL.md`'s `metadata.version`, and the SHA-256 of every file the importer wrote. Edit detection compares against `files`. |
| `door`, `installedAt` | Which door wrote it (`settings`, `agent`, `cli`, `update`, `switch`, `adopted`, `kept`, `restore`) and when. |
| `updates` | `auto`, or `off` when a person chose Stop automatic updates, Keep my version or a restore. |

Three rules keep a package from forging its own receipt on case-insensitive file systems: the importer strips any file whose folded name is `.biorouter-receipt.json`, the receipt is written last with `create_new`, and the reader accepts it only from a directory listing entry whose name matches byte for byte. The model never sees the file (`find_supporting_files` skips it).

**Which doors write one.** An install by registry id (`skill_package::baam::plan_for_registry_id`: the BAAM dialog, `POST /skills/packages/install` with `registryId`, the agent's `installMarketplaceSkill`) downloads the pinned address and checks the digest before opening the archive. Every other door (Add Skill by URL or `.zip`, `biorouter skill install`, `importSkillPackage`) writes a receipt only when the archive's digest equals the one BAAM publishes for the id it plans as (`recognise_by_digest`).

## The published side

`landing/declarations.json` carries a `skills` map, built from `landing/catalog/skills.json` ([The BAAM catalog](baam-catalog.md#declarations)): for each id its `version`, `sha256`, `kind` (`skill` or `bundle`), `status` (`active`, `superseded` with a `replacement`, or `retired`) and, for a bundle, its `components`. The reader (`marketplace_declarations::skill_release`) checks each row on its own, so a bad row drops that skill and never the credential rows the secret guard relies on. No address is published: one function in Rust and one in JavaScript derive it from the id, and a case table holds them together.

## When the check runs

| Trigger | What it does |
|---|---|
| Daemon start | The leftover repair runs at once. The first run waits for the declarations fetch the daemon already makes at start, for at most 60 seconds, and starts no earlier than 30 seconds after the server listens. It never fetches a second time. |
| Every 24 hours | While the daemon runs, with a fresh fetch; one hour after a run that had no live copy. This is the daemon's own timer: it does not wait for a terminal session's run. |
| On demand | The desktop menu's **Check for Extension and Skill Updates**, the Skills page, `biorouter skill update`, the agent's tools. A result under a minute old is reused. |
| Interactive terminal | `biorouter session` makes the same run in process, so a person who only uses the terminal is covered, at the daemon's cadence: only when no whole run has applied (or could have) in the last 24 hours, or in the last hour after a run with no live copy (`update::scheduled_run_due`). A session that finds a run due claims it before it fetches (`update::claim_scheduled_run`), so sessions opened together, or while a run is being made, cost one fetch and one walk between them; a session that is not due, or that finds the run claimed, fetches and reads nothing. |

One run at a time per machine (`<state>/skill-updates/run.lock`). A scheduled run that finds it held skips; an on-demand run waits up to 30 seconds.

**Only a live copy acts.** A run downloads, applies, adopts and switches only from a declarations copy this process fetched in the last 25 hours. From the last good or the embedded copy it computes states for display and changes nothing.

**A running chat defers applying.** When a turn runs in the daemon and no person asked, the run computes states for display, then looks again every 5 minutes for up to 2 hours and applies once the turns stop. A terminal session waits the same way for its own turn (the agent's loop phase), looking every 5 seconds, and fetches nothing until the turn has ended.

A turn can also start after a run has begun. So a run nobody asked for looks again before each skill, and once more in the installer immediately before the folder is moved (`InstallOptions::turns`), after the download and the staging. A turn running at any of those points ends the run's changes: the skill it had reached and every one after it stay as they were, nothing more is downloaded, and the rest is done once the turn ends, within the same 2 hours (`update::run_between_turns`). The one gap is the instant between that last look and the rename, which a turn can still start in. A run that left something is not recorded as the day's run. A person's request applies at once, turn or no turn.

Each process sees only its own turns. The daemon does not see a turn in a terminal session, and a terminal session does not see one in the daemon or in another terminal, so a skill can change under a turn that runs in another Biorouter process.

**Cadence.** The daemon and the terminal use one interval, `update::SCHEDULED_EVERY` and `update::OFFLINE_RETRY`, and one deferral limit, `update::DEFER_LIMIT`. A whole run that applied, or would have with a live copy, is recorded in `state.json` (`lastApplyingRun`); a run that only computed states for display, that a turn stopped, or that was a person's approval of a few items, is not. The claim is in the same file (`runClaim`), stamped before the fetch and cleared by the run that is recorded. A claim whose run never finished (the session was closed, or its turn never ended) lapses after an hour, and one stamped later than the clock now reads holds nothing. The daemon claims its runs too, so a terminal opened meanwhile leaves the run to it, but it keeps its own timer and runs whatever the record says: a daemon and a terminal can each make a run in one day.

## What a run compares

For each folder in Biorouter's own skills root with a valid receipt:

1. Skipped when `updates` is `off` or the name is a shipped skill.
2. No published row: `notListed`, left alone.
3. **Up to date** when the published digest equals the receipt's. Nothing else is evaluated, so a folder already switched to a redirect stub, or a retired skill installed after it was retired, is never acted on again.
4. Retired: `retired`, kept working, no more updates.
5. Published version older than the installed one: `newerThanBaam`, never applied.
6. Superseded: [the switch](#superseded-and-retired-skills).
7. Otherwise an update exists. Unchanged files are updated; changed files are `changedLocally`.

Component receipts sharing a bundle share one download. A component gone from the new release is left installed (`notInRelease`); a component the release added is installed only when every receipt of that selection chose `all`. A component whose new release is a redirect stub, because its bundle was superseded or the bundle moved it, takes [the switch](#superseded-and-retired-skills) as a whole skill does, and one the release retires is left installed and working.

A run downloads only archives it is about to apply or compare, one at a time and at most 40 per run.

**What a run reads.** Every folder with a valid receipt is walked, because the walk is what tells an edit apart. A folder without a receipt is walked only when BAAM publishes a skill of its name; any other folder is a person's own, and the run never opens its files. Files are hashed in 64 KiB pieces, so a large data file is never held in memory whole.

**Offline, lag and failures.** Offline is silent. A downloaded archive whose digest does not match the published one installs nothing: it is the window before BAAM's listing is redeployed (`waitingForBaam`, quiet), and after 7 days with the same digest it becomes a failure. A transient failure (a download, a file Windows holds open, a full disk) is reported only after three runs spanning 48 hours; a lasting one (an archive the importer refuses, a plan that does not match the receipt) is reported once per published digest.

## Applying an update

Every write, whether an install, an update, a switch, a restore or a receipt written in place, goes through one function, `skill_package::install::install_in`, which holds a per-folder lease (`skill_package/lease.rs`) for the whole of it. The lease is the only one: removal takes the same lease. `install_in` takes the expectation the caller compared against (`Expect::Receipt`, `Expect::Unmanaged`, `Expect::Absent` or `Expect::Anything`) and refuses with `InstallRefusal` if the folder changed between the check and the write, so a person's edit made while a run was downloading is never overwritten.

Stopping, resuming and restoring a skill take that lease and not the run lock, so a person may do any of them while a run is going. The run then keeps what they did: a skill whose receipt was set to `updates: off` while its update downloaded is recorded as stopped, not as a copy the person changed, and when the run writes its rows (`Engine::finish`) it reads each receipt again, so a row it decided before the person acted takes the receipt's `updates` and version. An approval (`apply_waiting`) writes only the rows it changed.

The new tree is staged beside the root and verified by reading it back, the old folder is renamed into the backup, and the staged tree takes its place. A crash between the renames is repaired at the next start (`repair_at_start`). What stays the same across an update: the install folder's name, every per-chat and machine-wide choice about the skill, and the skill names the catalog reports, so a chat that had the skill on keeps it on.

## Backups

`<backup root>/<install id>/<UTC timestamp>-<reason>/`, where the backup root is `skill-backups` beside the skills root's real location, so keeping one is a rename on the same file system. Each holds the replaced tree and a `backup.json` (reason, from and to versions and digests, registry id, whether it is routine, time). Reasons are `update`, `adopted`, `switch`, `changed`, `restore` and `replaced`.

Two pools per install id, three each: **routine** backups (an unedited release, which can be downloaded again) and **a person's copies** (an edited copy, a copy that had no receipt, anything that differed from its receipt). A run of routine updates can never push out a copy the person changed. Each pool prunes itself, with no age limit.

**Deleting saved copies.** A person deletes one backup or all of a skill's: **Delete saved copies** in the row menu (after a confirmation), `biorouter skill update --delete-backups <id> [--backup <name>]`, or `POST /skills/updates/backups/delete`, each through `install::delete_backups_in` under the skill's lease.

**Removing a skill** deletes its routine copies with it, under the same lease, because BAAM can serve each of them again. It keeps the copies of the person's own edits (`routine: false`), still at most three, and takes no new one: each kept copy is the one an earlier update saved, so edits made since that update go with the skill, and every surface calls them earlier copies. Only a copy whose `backup.json` says it is routine is deleted: one whose `backup.json` is damaged or missing may hold an edit, so it stays on disk, and the skill's folder in the backup root goes only once it is empty. Such a copy cannot be listed or restored from Biorouter; its files are under `tree/` in its folder. The remove confirmation on the Skills page (on the desktop and in a `biorouter serve` browser) says in one line how many are kept and that they can be deleted there. `biorouter skill remove` prints the same line, the agent's removal card asks with it and its result carries it (`keptSavedCopies` and `notice`), and so does the reply of `POST /skills/packages/remove`. The kept copies, and any that an older build's removal or a removal outside Biorouter left, are listed at the foot of the Skills page under **Saved copies of removed skills**, each with **Put back** (the newest copy) and **Delete**, and in `biorouter skill update`'s output under the same heading, with the commands that put one back or delete them.

**Restore** copies the chosen backup back whole (symbolic links and modes kept) through `install_in`, checks the copy reads back the same, keeps the current folder as a `restore` backup, and leaves a receipt with `updates: off`, so the person's choice sticks until **Resume automatic updates**. The backup is deleted only after the copy has taken the folder's place: staging sits in a `.br-import-*` folder that the start repair deletes, so a restore that a crash or a failed swap cut short leaves the backup where it was.

## The history

`<state>/skill-updates/updates.jsonl`, one JSON object per change: the skill, its registry id, from and to versions and digests, the published digest compared against, the time, the result (`updated`, `adopted`, `adoptedUpdated`, `switched`, `restored`, `kept`, `heldChanged`, `heldNewer`, `waitingForBaam`, `failed`, `retired`, `stopped`, `resumed`), the door, the backup it kept and a reason. A held or failed state is written once per published digest, so the file grows only with real events. The Skills page shows each skill's latest line in its InfoTip and the whole file under **Update history**. A problem report (the diagnostics bundle) leaves the file out on purpose: the bundle reads one chat and its request logs, the component logs, `config.yaml` and the scheduler's files (`crates/biorouter/src/session/diagnostics.rs`), and this log is machine-wide, so `biorouter skill update --history` prints it when a report needs it.

## A skill the person changed

An edit is a listed file whose digest differs or that is missing, a file not listed (except files tools make on their own: `.DS_Store`, `._*`, `Thumbs.db`, `desktop.ini`, `__pycache__/`, `.ipynb_checkpoints/`, `*.pyc`), or a symbolic link.

Files tools make on their own are never listed in a receipt, even when a release's archive ships one: the importer still writes it, but `receipt::plan_digests` leaves it out, as the walk does, and a listed one is never compared. Otherwise a stale `__pycache__/*.pyc` that Python later removed would read as the person's edit and hold every later update.

The automatic path never touches an edited skill. It becomes `changedLocally`, the person is told once per published release, and every surface offers **Update** (the edited copy is kept as a `changed` backup) and **Keep my version** (`updates: off`, history `kept`).

A run that cannot act (`biorouter skill update --check`, a check deferred while a chat's turn runs, or one without a live copy) says the same about a changed copy, and changes nothing: it records `changedLocally` and leaves the history line and the notice to the run that holds the copy.

**Checking for updates never authorizes replacement of an edited copy.** A global check from a person waits for leases and can apply clean changes. The ordinary Update and Update all controls check selected folders under the same edit protection. Even if the user edits a file after the page loads, the check must preserve that edit. Only a separate approval can replace it. On the **Edited copy** item, **Update** or **Switch** grants approval for that item. In the CLI a yes to the question or `--yes` grants approval. The HTTP approval path is `POST /skills/updates/apply`, which reaches `Engine::apply_waiting`.

## Skills installed before receipts

A folder without a receipt is adopted only when all of these hold: it sits directly in Biorouter's root as a real folder with no symbolic link; its name is not shipped; its name is a published id of the folder's shape (a single skill's `name` equals the id and is no bundle's component name; a bundle's `biorouter-package.json` `id` equals it); its latest history line is not `restored`, `stopped` or `kept`; and it carries evidence that it came from BAAM, one of:

- **the BAAM marker** ([Provenance](provenance.md): in every `SKILL.md` a plain `metadata.version` and a known `metadata.origin`, with `metadata.curated_by`, when present, exactly the generated curator line, all one version, and a generated `PROVENANCE.md` when one is present);
- **a whole tree BAAM released before the marker.** Releases before 2026-11-22 carried no marker. `skill_package/legacy_trees.json` lists the tree digest of every committed unmarked state of every BAAM skill folder in the biorouter-skills history (129 skills, 333 trees), as `receipt::tree_digest` computes it from a folder on disk: SHA-256 over `<path>\t<sha256>\n` for each file in path order, without the receipt, the package record and files tools make. `scripts/write-skill-legacy-trees.py` wrote it once; the set is closed, because every later release carries the marker. A folder whose digest is listed is byte for byte a BAAM release, so it counts as unchanged and older than the current release.

The engine then downloads the current release and compares. The same files: a receipt is written (`adopted`). Different, an older marker version (or a legacy tree) and the same shape: it is updated, with an `adopted` backup. The same version with different files, or a component added or removed: held as `changedLocally`. A newer marker version: held quietly.

A folder named and shaped like a published skill with neither piece of evidence (an edited copy of a release from before the marker, or a person's own skill of the same name) is never touched and costs no download. Its state is `notTracked`: the row's InfoTip says nothing ties it to BAAM, so it is not updated, and the row menu offers **Replace with the BAAM version**, the ordinary install by registry id, keeping the folder as a backup.

## Superseded and retired skills

**Retired** skills stay installed and working; the row says so, and nothing is downloaded.

**Superseded** skills switch once, automatically, under the same deferral as an update:

1. The published stub release is downloaded and must agree with the row: every `SKILL.md` a redirect stub naming the row's replacement. Any disagreement is a failure, and nothing changes.
2. An edited copy waits for the person (**Switch** or **Keep my version**).
3. The replacement is used where Biorouter already manages it, or installed from BAAM. If any skill root holds some other skill under the replacement's name, the switch waits (`switchWaiting`) and nothing is pinned onto it. The replacement must also work: a copy that is a redirect stub itself, or that lacks the part the stub names (`<bundle>/<part>`, which an older copy of the bundle may not have yet), leaves the old skill as it is (`superseded`, with the reason in its row) until it does.
4. Every choice saved under the old name is pinned onto the replacement (`skill_redirects::keep_choices_through_switch`, the same rule the stub's redirect applies at read time), in every chat and in `skills-config.json`. A chat that saved no choice about the old name is not written.
5. Only then the stub is installed over the old folder, with a `switch` backup.

A component installed as a skill of its own switches the same way, one component at a time: the stub names a part of the replacement (`<bundle>/<component>`), which is used where the whole bundle is installed and has that part working, or, where the whole bundle is not installed, installed from BAAM as a component of its own with the same selection, and the component's choices are pinned onto the name the replacement answers to there. Until a switch lands, the component keeps working. A component whose bundle retires it is kept working, never replaced by the retired notice.

If the stub cannot be written after step 4 (another process holds the folder's lease, a turn started, or the person edited the folder while the stub downloaded), the pins stay, and they are harmless: they name only the replacement, which is installed by then, so the old skill keeps working with every choice it had. The switch is tried again on the next run (or waits for the person, for an edited folder) and finds nothing more to pin.

## What is never touched

- A folder in Biorouter's root with neither a valid receipt nor the adoption evidence (`notTracked` when it is named like a published skill). A folder without a receipt whose name BAAM does not publish is not even read.
- Every other skill root: `~/.claude/skills`, `~/.config/agents/skills`, project roots and every extension's `skills/` folder. Skills inside an extension update with their extension.
- Biorouter's shipped skills and the knowledge bundle (`is_shipped_entry_name`, then `refuse_shipped` inside `install_in`).
- A receipt the reader does not understand, a skill whose updates a person stopped, and a skill BAAM no longer lists.

## Surfaces

Every state reaches every surface. None shows a success toast.

- **The Skills page** (`components/skills/SkillsView.tsx`, `SkillUpdateControls.tsx` and `components/library/`) shows installed items under **Yours**. Expand **Local** or search for an item. Open its details for version and state. **Update** on an ordinary row and **Update all** with a count request only eligible automatic updates. An edited copy requires a separate decision. Choose **Review**, then open the item to see what will happen to your edits. **Keep my version** stops automatic updates for that item. Use the row menu to stop or resume updates, restore a backup or delete saved copies where available.
- **More skill actions** contains **Check for skill updates** for a global check and **Update history** for the machine's history. The served page uses the same daemon routes. The embedded **Marketplace** identifies installed packages by their catalog records.
- **Notices, said once per surface.** `ExtensionUpdateReporter.tsx` claims this surface's notices (`desktop`, or `served` from a served page) through `POST /skills/updates/notices/claim` with the person's proof, on mount and whenever a catalog change carries an `updateAvailable` or `updateFailed` skill row, and shows only what comes back: a warning with **Review** for an edited skill, an error with **Debug with Biorouter** naming `biorouter skill update <id>` for a failure. The daemon records claims per surface in `<state>/skill-updates/state.json`, so a notice is shown at most once on the desktop, once in served browsers and once in the terminal. A caller with only the secret cannot claim, so it cannot use a notice up.
- **Command line.** `biorouter skill update [ids...]` checks, applies clean updates at once, then asks per waiting item, defaulting to no. `--check` reports only and exits non-zero when an update failed; `--yes` answers yes; `--stop`, `--resume`, `--restore [--backup <name>]`, `--delete-backups <id> [--backup <name>]` and `--history [id]` mirror the Skills page. `biorouter skill list` shows each BAAM version and state; `--backups` lists backups. An interactive `biorouter session` prints at most one dim line before the first prompt about what the terminal has not been told.
- **Agent.** `checkSkillUpdates` (read only) lists each skill's state and latest history line; `refresh: true` reads BAAM's listing again without applying anything. `updateSkills` (approval with proof of a person) takes `action` `update`, `switch`, `stop`, `resume` or `restore`, `ids`, and `includeChangedLocally`, which must be set to overwrite a person's changes. `removeSkillPackage`'s card and result say how many saved copies of the person's edits outlive the skill. On `biorouter serve` the roster withholds `updateSkills` with the other proof-backed skill mutations (SD-8).

## The HTTP routes

All under the daemon secret, in `crates/biorouter-server/src/routes/skills.rs`, with file work on a blocking thread.

| Route | What it does | Extra gate |
|---|---|---|
| `GET /skills/updates` | Each tracked skill's last state, backups and latest history line. No network. | none |
| `GET /skills/updates/history` | The history, newest first, optionally for one skill. | none |
| `POST /skills/updates/check` | Check now and apply clean updates and switches. Without a person, applying defers while a turn runs. | a person only to skip the deferral |
| `POST /skills/updates/check-selected` | Check ordinary automatic updates for a nonempty set of install folder IDs. Never approves replacement of edits. | a person |
| `GET /skills/updates/notices` | Notices not yet shown on a surface, without marking them. | none |
| `POST /skills/updates/notices/claim` | Notices not yet shown on `desktop` or `served`, marked shown there. | a person |
| `POST /skills/updates/apply` | Approve waiting items and keep backups. An empty list means **all waiting items**. | a person |
| `POST /skills/updates/settings` | Stop or resume one skill's automatic updates, or keep a person's copy. | a person |
| `POST /skills/updates/restore` | Restore a backup (the newest by default) with updates off. | a person |
| `POST /skills/updates/backups/delete` | Delete one saved copy, or all of a skill's, installed or removed. | a person |
| `POST /skills/packages/install` | Accepts `registryId`, exclusive with `url`, `filePath` and `planId`. | unchanged |

"A person" is `routes::shell::package_removal_allowed`, the admission package removal already makes: the user-action proof on a daemon that holds a key, or the person in the served page on a keyless `biorouter serve` daemon ([SD-21](../deployment/serve-decisions.md)). A caller with only the secret, which is what a chat's shell that recovered it has, gets a refusal. So does a request that names a provider in `X-Caller-Provider`, which marks a model, so the served page sends that header on its other requests but never on these (`personHeaders` in `ui/desktop/src/components/skills/skillUpdates.ts`); until it stopped, a page whose host had a provider configured could not act at all.

A check, an approval, a stop or resume, a restore and a deletion of saved copies each run as a task of its own that the request waits for (`to_the_end` in `routes/skills.rs`), so a window closed in the middle of a run leaves the run to finish and write its history and rows.

### Checking selected folders

Send `{"ids":["folder-name"]}` to `POST /skills/updates/check-selected`. Use the install ID from the overview. A bundle is one folder. The daemon checks the person's proof, rejects an empty list and deduplicates IDs. Never retry against `/check` or `/apply` when this endpoint is unavailable. A legacy global check could ignore the body and a call to Apply could approve a local edit.

Under the machine lock, the engine limits work to managed folders still set to automatic updates with state `updateListed` or `failed`. It verifies the receipt's registry identity and shape. It checks edits and intervening stop or keep decisions again under the installation lease. Untracked, edited, held and stopped copies remain untouched. Adoption, switches and changes requiring extra installations belong to the global flow. A stale selection can legitimately change nothing.

The response contains the complete refreshed `overview` and a `report` scoped to this selection. Use `report.changed` for the actual changes. The check neither reuses a global report nor postpones the next scheduled check. Without live declarations it cannot install. The person gate applies even to a single retry. Handle invalid requests (400), refusal (403), unknown IDs (404) and a busy updater (409) without widening the selection.

## No off switch

Extensions have no global switch, so skills have none. A person stops one skill's updates with **Stop automatic updates**.

## Tests

For selected checks, cover empty and unknown IDs, missing proof, mixed eligible and held rows, duplicate IDs, a second eligible folder outside the selection, edited files and intervening stop or keep decisions. Confirm a selected run leaves the global schedule intact.

- `cargo test -p biorouter --lib -- skill` covers the receipt, the lease, backups (on one file system and copied across two), adoption, edits, files tools make, switches, turns that start during a run, the claim, the history and the notices (`skill_package::update_tests`, `receipt_tests`, `baam_tests`, `tests`), with offline fetchers and negative controls. The switch tests that pin choices into a session store (`a_switch_carries_every_saved_choice_to_the_replacement`, `a_switch_that_stops_after_pinning_leaves_the_old_skill_working`) each run in a process of their own, against Biorouter's own skills root under a relocated path root, because the switch reads the process-wide catalog.
- `cargo test -p biorouter-server --lib -- routes::skills skill_updates` covers the tokenless person gate, the registry id rule, the removal reply, the deferral and the schedule's timing.
- `cargo test -p biorouter-server --test skill_updates_no_user_key` covers SD-21 on a keyless `biorouter serve` daemon: the served page is admitted, a caller with only the secret (or naming a provider) is refused, and the reads need only the secret.
- `cargo test -p biorouter-cli --lib` covers the terminal's notice line, and the terminal run's cadence, sessions opened together, and its wait for the session's own turn.
- `ui/desktop`: `npx vitest run src/components/skills src/components/baam` covers the rows, the strip, the menus, Browse matching and the notices.

## Related documentation

- [The skill catalog](skill-catalog.md): the roots, the catalog every surface reads, and redirects for superseded and retired names
- [Skill packages](skill-packages.md): the one import pipeline, which every update goes through
- [The BAAM catalog](baam-catalog.md): where the published `skills` map comes from, and how to release a skill
- [Provenance and credits](provenance.md): the marker lines adoption reads
- [Serve decisions](../deployment/serve-decisions.md): SD-21, who may act on skill updates in a served browser
