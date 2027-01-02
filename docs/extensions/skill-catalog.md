# The skill catalog

> **What this is.** How BioRouter decides which skills exist, which of them are on, and how a per-chat choice differs from a machine-wide one. Reference for the daemon-served catalog introduced by issue #113.
> **Status:** Current. The catalog, the `/skills/*` routes and the composer's per-chat toggles are shipped. Superseded names resolve to their replacement since 2026-11-28 (J-P06). Built-in skills are served from the binary's text, supporting files included, since 2026-12-03 (J-P01). Plugin folders and links into one folder are bundles, and every row carries the `choice` its switch saves, since 2026-12-14.
> **Audience:** contributors, and anyone debugging a skill that is installed but not usable.

## The one-sentence version

There is one catalog, the daemon owns it, and everything — the model's
`listSkills`, the composer's picker, Settings, the CLI — reads that one answer.

## Why it had to become one thing

Before this, three surfaces answered "which skills exist?" independently, and
they disagreed:

| Surface | Roots scanned |
|---|---|
| The agent (`skills_extension.rs`) | seven kinds, including `~/.config/biorouter/extensions/<name>/skills` |
| The desktop picker (`skillUtils.ts`) | three |
| `biorouter skill list` | the agent's, by calling into it |

So a skill bundled inside an installed extension — BiorOffice's Word, Excel and
PowerPoint skills; MarkItDown's converter — was loadable by the model, listed by
the CLI, and had **no row in the interface**. Toggling it was not possible
because there was nothing to toggle.

A second scanner with a different root list is not a bug you fix once. The lists
drift again the next time a root is added. So the renderer no longer scans: it
fetches.

## Where each piece lives

| Concern | Home |
|---|---|
| The root list, with provenance | `crates/biorouter/src/agents/skill_catalog.rs` — `roots()` |
| Discovery and bundle derivation | `SkillCatalog::scan` |
| The enablement rule | `skill_catalog::compose_state`, asked through `skill_catalog::Composition` |
| Superseded names | `crates/biorouter/src/agents/skill_redirects.rs` |
| Built-in skills and their supporting files | `crates/biorouter/src/agents/builtin_skills/`, embedded by `skills_extension.rs` and `skills_extension_assets.rs` |
| Machine-wide preference | `~/.config/biorouter/skills-config.json`, `disabled[]` |
| Per-chat deviation | the session row, `extension_data` key `workspace_skills/v1` |
| HTTP surface | `crates/biorouter-server/src/routes/skills.rs` |
| Interface | `ui/desktop/src/components/skills/useSkillCatalog.ts` |

Every interface surface that lists skills reads that one hook: Settings
(`SkillsView`), the composer picker (`BottomMenuSkillSelection`), the
`@`-mention list (`MentionPopover`) and the workflow resource picker. The
renderer's own scanner — `loadSkillsFromDirs`, `ALL_SKILL_DIRS`,
`OTHER_SKILL_DIRS` — is **deleted**, along with `skillUtils`'
`BUILTIN_SKILL_NAMES`: "did Biorouter put this here?" is answered by
`CatalogSkill.builtin`, in the process that owns the seeder.

`SkillsClient::get_default_skill_directories()` still exists, and the CLI still
calls it, but it is now the paths-only view of `roots()`. **Adding a root means
editing `roots()` and nothing else.**

## The five roots, in override order

Later wins, so a skill of the same frontmatter `name` further down shadows one
above it, except that a live skill always beats a redirect stub of the same
name, in either order (see [One name, one meaning](#one-name-one-meaning)).

1. `~/.claude/skills`
2. `~/.config/agents/skills`
3. `~/.config/biorouter/skills`
4. `~/.config/biorouter/extensions/<extension>/skills`, one root per installed
   extension, sorted so two extensions shipping the same skill name resolve the
   same way on every start
5. the working directory's `.claude/skills`, `.biorouter/skills`, `.agents/skills`

A skill's identity is the `name:` in its frontmatter, never its directory name.

In root 3, a built-in skill's seeded folder is served from the binary's text,
whatever its file says (see [What a built-in skill is served from](#what-a-built-in-skill-is-served-from-and-the-files-it-ships-j-p01)).
Another folder in that root whose frontmatter claims a built-in skill's name
loads like any other skill. The list above does not order two folders of one
name in one root, so which of them serves the name is decided by the order
`read_dir` lists them. A skill of that name in a later root overrides both,
which is how a person replaces a built-in skill for one project.

Two roots that are one folder (started from the home folder,
`<cwd>/.claude/skills` is `~/.claude/skills`) are read once, under the first
one's source. Reading it again last used to label every Claude skill
"Project" and let it override Biorouter's own folder for a shared name.

## Bundles

A **bundle** is one catalog entry that holds several skills: one row on the
Skills page with its skills under it, one switch, one entry in what the model
sees. Each direct child of a root is read as the first of these that fits:

| Child of a root | What it is | Bundle id |
|---|---|---|
| a folder with `biorouter-package.json` | an installed package; its record names the skills | the folder name |
| a folder with its own `SKILL.md` | one skill | none |
| a folder with `.claude-plugin/plugin.json` or `.codex-plugin/plugin.json` and `skills/<x>/SKILL.md` | a plugin folder | the folder name |
| a folder of `<x>/SKILL.md` folders | a bundle folder | the folder name |

Folders whose names start with `.br-` are Biorouter's own staging folders and
are never read. Each root is read in name order, so the same tree gives the
same catalog on every machine.

### Links into one folder

People who share skills between Claude Code, Codex and Biorouter often keep
them in one folder of their own and link each skill into a skills root:
`~/.claude/skills/kit-email -> ~/kit/kit-email`, and so on. Claude Code and
Codex list each link as a separate skill. Biorouter groups the links of one
root that resolve to sibling folders of one real folder P into one bundle,
when all of these hold:

1. at least two links resolve to two different skill folders in P;
2. P shows it is one thing: it has a plugin manifest, or one of the skills is
   named after P (its folder or its frontmatter `name`). A `README.md` is not
   enough, since many folders have one;
3. P has no `SKILL.md` of its own;
4. P is not a disk root, a skills root, the home folder, or Desktop,
   Documents or Downloads;
5. when P is named `skills`, the folder above it is used, and only if that
   folder has a plugin manifest;
6. P is not a repository root (`.git`), unless it has a manifest;
7. the id is free: no bundle folder in the same root, no links bundle of an
   earlier root and no skill named `<id>/` holds it;
8. the id is the manifest's `name` when it is one plain word, else P's
   folder name.

A link that resolves to the root, to a folder above it, or into any skills
root stays a single skill. Everything else in P (a `corpus/` of private mail,
notes, a README) is never listed, read or sent: a links bundle's supporting
files leave out any file inside P but outside the skill's own folder, so a
skill that links to `../corpus` does not hand its files to the model. The
only files Biorouter opens in P are the evidence (`SKILL.md`, `.git` and the
two manifests), each a regular file that is not a link, read without
following links and capped at 256 KB.

The catalog watches P and each piece of evidence, so adding a manifest or the
skill named after P regroups the links at once.

### What a bundle row says

`description` is the plugin manifest's description, else the description of
the skill named after the bundle, else the package's entry point's. It is safe
to show a model. `summary` is the first sentence of the bundle folder's
`README.md`, read (64 KB at most) only when there is no description and never
for a links bundle; it is for the person's screen, and no model path reads it.

`switchState` is `on` when every skill in it is on, `off` when none is, and
`some` otherwise. Old-name stubs do not count.

### The choice: what a switch saves

Every skill and bundle row carries `choice`, the exact text its switch saves
in `add`, `remove` and `disabled[]`:

| Row | `choice` |
|---|---|
| a single skill | its name |
| a bundle folder, plugin folder or package | the bare id |
| the skill in such a bundle named after it | `<id>/<name>` |
| any other skill in such a bundle | its name |
| a links bundle | `<id>/` |
| a skill in a links bundle | its name |

So a bundle and the skill named after it are two switches. Before this, a
skill named after its bundle saved its bare name, which also switched the
whole bundle. Readers also accept `<id>/` and `<id>/<member>` for any kind of
bundle (`skill_bundles::ChoiceIndex::canonical`), and an entry nothing
installed answers to is kept as it is, never pruned.

One function decides each write, `skill_bundles::ChoiceIndex`:

- **Per chat** (`session_write`). A bundle's switch first clears its skills'
  own entries, because a skill's own entry beats its bundle's (steps 1 and 2
  below), then saves the bundle's choice. A links bundle switched off also
  saves each skill's choice, so they stay off in a version that does not read
  `<id>/`, and if the links stop being one bundle.
- **Machine-wide** (`machine_write`). A skill on removes its choice, and if
  its bundle's choice is listed, removes that and lists every other skill of
  the bundle. A skill off lists its choice unless its bundle is listed. A
  bundle on removes its choice and every skill's. A bundle off removes the
  skills' choices and lists its own; a links bundle also lists every skill.
  The desktop and the CLI write `skills-config.json` with this same rule; the
  cases they share are `crates/biorouter/src/agents/skill_choice_cases.json`.

`POST /skills/session` reads each entry as a choice, exact first. A name the
model typed (`setSkillEnabled`, `workspace_set_tools`, a spawn's skills) means
the skill of that name first, then `<id>/`, `<id>/<member>` or
`<id>:<member>`, then a bundle by its id.

### Slash commands

Every skill has a command: `/name`. When a Biorouter command, a reserved word
(such as `crew`) or one of the person's workflow commands already holds the
name, the command is `/<bundle>:<name>` for a skill in a bundle and
`/skill:<name>` for one outside. A name with a space, `/`, `\` or `:` in it
has none (`slash` is null). `/<id>` of a bundle loads the bundle.

Only the message's first word counts: `/`, the exact name, then a space or the
end. So `/Users/someone/file` and `/tmp` are plain text. The message is stored
as it was typed, and the skill loads as if it had been picked, through
`loadSkill`, which refuses a skill the chat switched off.

### What the model sees

The inventory lists each bundle as one entry, `{"<bundle>": [its skills]}`,
after the plain names; a chat with no bundle but the shipped Knowledge bundle
gets the same bytes as before, so its prompt cache holds. ⚠ A chat that has
another bundle gets a different inventory from the one it had before this
change, once, the first time it runs on a build with it. `listSkills` and
`searchSkills` list a bundle as one row with its skills. `loadSkill` takes a
bundle too: it loads the skill named after the bundle (or the package's entry
point) when that is on, else a short list of the bundle's skills that are on.

A loaded skill in a bundle that is not a package Biorouter installed (a
plugin folder included) is given its own folder only, never the bundle
folder, with the line "Paths that start with ../ are the other skills in this
bundle." So a README or any other loose file beside the skills is never named
to the model.

A workflow's `skills:` list is read the way a saved choice is read: a bundle's
choice (`kit` for a folder, `pen/` for links) adds every skill of the bundle,
and a skill's choice or spelling (`kit/kit`, `pen:pen-mail`) adds that one.
For links the bare name is still the one skill it always meant.

In the terminal, `/skill:` completes every skill's name and each bundle's
choice, read from this catalog rather than from a walk of its own.

### Removing

Each row carries `removal`: `folder`, `link` or `none`. A shipped skill, an
extension's skill, a skill inside a bundle, a links bundle, and a plugin folder
outside Biorouter's own root have none. A folder that is itself a link is
removed as a link, and only the link goes; a link whose folder is gone can be
removed. Three of the `none` rows are also refused by every door that removes,
because a screen is not the only door and the route takes any skills root by
name:

- a skill or bundle in an installed extension's skills folder, with a sentence
  that says to remove the extension instead (the rows and the door ask one
  test of the catalog's record of its roots,
  `skill_catalog::shipped_by_extension`);
- one link of a links bundle, which would look like removing the bundle and
  leave the rest;
- a plugin folder outside Biorouter's own root, which is usually someone's
  checkout, with `.mcp.json`, `.env` and other files a removal would take
  with it.

The `/skills/packages/remove` route answers 409, and `biorouter skill remove`
and the model's `removeSkillPackage` refuse before the approval card, all with
the same sentence (`skill_package::removal_refusal`). The id is read the way
the removal reads it, so `Plug` and `plug/` name the same folder as `plug`.
`skill_package::remove_keeping_choices` asks the same question before it writes
anything, and the function that deletes (`remove_in`) refuses a plugin folder
outside Biorouter's own root again, so a new door cannot skip the rule. Both
tests are the catalog's own: a plugin folder is one with a plugin manifest and
neither a `SKILL.md` nor a package record at its top
(`skill_catalog::is_plugin_folder`), so a single skill that carries a manifest
keeps its Remove. The model's `searchSkills` never offers a links member as
removable.

## Two scopes, and why they must not be confused

**Machine-wide** is `skills-config.json`. It is shared with
`biorouter skill enable/disable` and with every other window, so writing to it
from a chat would change every other conversation.

**Per-chat** is `workspace_skills/v1` on the session row: an `add` list and a
`remove` list, each holding the `choice` of a skill or a bundle (see
[The choice](#the-choice-what-a-switch-saves)). It is a *deviation*
from the machine-wide answer, not a copy of it, so a machine-wide change still
reaches a chat that has no opinion about that skill.

Precedence, most specific first. One function, `compose_state`, holds it, and
both the model's filter and the interface's switch read it. A choice saved under
a superseded name is first carried onto the skill that replaced it, so it takes
part in this order as that skill's own entry; see
[Superseded and retired names](#superseded-and-retired-names).

1. the session `add` list names the skill
2. the session `remove` list names the skill
3. the session `add` list names the skill's **bundle**
4. the session `remove` list names the skill's bundle
5. `skills-config.json` names the skill or its bundle
6. a Context switched off in Settings → Contexts is off. ⚠ A Context id may
   name a **bundle**: `knowledge-bases` covers the four knowledge-format skills
   plus `update-soul`, so this step tests a skill's bundle as well as its own
   name, exactly as step 5 does

Steps 5 and 6 are the machine-wide answer, and they decide only a chat with no
opinion of its own. So a Context follows the same rule as every other skill: a
per-chat `add` turns on a Context switched off in Settings, in that chat only,
and a per-chat `remove` turns off one that Settings has on (owner ruling,
2026-11-13). The composer's Skills list offers these switches under **Built-in
contexts**. Before that ruling the Settings switch was tested first, so a
per-chat grant could not put a Context back, and the per-chat switch moved
without changing anything. A Context switched off in Settings stays loadable by
exact name either way (see [built-in/skills.md](built-in/skills.md)); one a chat
switched off is refused to that chat's `loadSkill`, like any skill a chat
switched off. The `multiplex` Context differs in three ways
([Multiplex](../agent-loop/multiplex.md)). It is off until a person switches it
on. Switched off, in the chat too, it still loads by name, and a search for
exactly that name finds it, because a person may ask for it in words. And it is no row of the prompt's list: a chat that can start
subagents gets its steps beside the message while it is on, and one line in the
prompt while it is off.

⚠ Steps 3 and 4 are why a per-chat bundle toggle persists the **bundle's** name
rather than expanding its members at click time: a bundle that later gains a
skill stays covered, where an expanded list would silently stop covering it.

## Superseded and retired names

The BAAM catalog never reuses a name. When a skill or a bundle component is
merged into another, its row keeps the old name with the status
`superseded_by:<target>`, and its folder holds a generated **redirect stub**: a
`SKILL.md` that keeps the old `name:` and carries the status in its frontmatter.
A retired skill's folder holds the same kind of stub with `status: "retired"`.

```yaml
name: taste-skill
description: "Moved: this skill is now part of Frontend Design (frontend-design). Use frontend-design instead."
metadata:
  version: "1.1.0"
  status: "superseded_by:frontend-design"
```

The target is a skill or bundle id (`frontend-design`, `systems-biology`), a
component as `<bundle>/<component name>` (`data-visualization/data-visualization-genome-tracks`)
or `<bundle>/<folder>`, or a shipped skill as `builtin:<name>`. The catalog's
rule D4 accepts both component spellings, so the app reads both, and only
inside that bundle: a member with that name, then a member in that folder.

⚠ Nothing outside the named bundle answers a `<bundle>/<part>` target, not even
a skill named `<part>`. A folder is not unique, and today's catalog already has
two folders that are another bundle's component name:
`comparative-genomics/ortholog-inference` (the component
`comparative-genomics-ortholog-inference`) beside `database-access`'s
`ortholog-inference`, and `restriction-analysis/fragment-analysis` (the
component `restriction-fragment-analysis`) beside `liquid-biopsy`'s
`fragment-analysis`. Taking the namesake would switch, load and inline other
content under the old name behind a notice that looks right. So a target whose
bundle is not installed, or whose installed bundle predates the move, resolves
to nothing and its line quotes the target as the stub writes it. A component
installed on its own, outside its bundle, does not satisfy the target either.

A target outside that id grammar (word
characters, `-`, `/`, `:` and `.`, at most 200 characters) makes the file an
ordinary skill, so no package can put prose into a notice. A plain id that names
both a bundle and a member of the same name means the bundle. That frontmatter
is the only place the app learns a redirect; it reads no network and no registry
field. A merge of a merge is followed to the last replacement, and a cycle, or a
chain that ends at a retired stub, resolves to nothing.

### Where the replacement is installed, the old name is the replacement

One module, `skill_redirects`, decides it, and every surface asks it.

**Saved choices carry, most specific first.** For a replacement `R` in bundle
`B`, a chat's choices decide in this order, and the first level that says
anything wins:

1. an entry naming `R` itself;
2. an entry naming an old name that resolves to `R`;
3. an entry naming `B`;
4. an entry naming the bundle an old name sat in, when the component moved to
   another bundle (W63 and W77 move perturb-seq, atlas-mapping and others this
   way).

Within level 2 or level 4 a removal beats an add, because the choices come from
different names and failing closed keeps content the person switched off from
coming back under the new name. A carried bundle choice applies to the moved
component only, never to the rest of `B`.

Level 2 above level 3 is the member rule, not a new one: a carried choice is
stored under `R`'s own name, so it is `R`'s own entry, and a member's own entry
has always beaten its bundle's. So a chat that switched an old name on keeps `R`
on when the person then switches `B` off, and one that switched an old name off
keeps `R` off when `B` is switched on. Only a choice naming `R` itself changes
that. The desktop has no switch for a bundle member, so that choice is made with
`setSkillEnabled`, `workspace_set_tools` or `POST /skills/session` naming `R`
(or the old name, which saves `R`).

A write that names both directions at once is settled the same way, at every
writer (`POST /skills/session`, `workspace_set_tools` and a spawn's
`add_skills` and `remove_skills` all call `choices_for_write`): a list that
names `R` directly beats one that reaches it through an old name, and between
two old names the removal wins. Machine-wide, `disabled[]` can only
switch things off, so an entry naming an old name, or the other bundle it sat
in, switches `R` off. A chat can still switch `R` on; machine-wide, turning the
old bundle on is the only way. `R`'s row then carries `keptOffBy`, the bundles
that keep it off (`Redirects::bundles_keeping_off`), so no surface reports `R`
as on or flips its switch back without a word: `biorouter skill enable` says
so, and the Skills page and the composer's Skills list on Home show one line
naming the bundle, with the way out in its InfoTip, and a switch that could not
turn `R` on says the same line once.

| Path | What happens |
|---|---|
| A chat's `add` or `remove`, and `skills-config.json`'s `disabled[]` | Carried as above. |
| The old name's row | Shows the replacement's `state`, so either switch moves both. It also carries `supersededBy`, `replacement`, and `carried`, the saved choices made before the move that now decide the replacement. |
| A new choice naming the old name: `setSkillEnabled`, `POST /skills/session`, `workspace_set_tools`, a spawn's `add_skills` and `remove_skills`, `biorouter skill enable/disable`, the desktop's switches | Saved under the replacement. Turning the replacement on machine-wide also clears the old names in `disabled[]` that would keep it off. `POST /skills/session` returns the notice in `notices`. |
| `loadSkill` | Loads the replacement's instructions behind one line naming the move, and the replacement's own switch decides. For a whole-bundle replacement it returns the stub's pointer, and the line names the bundle's skills, because `loadSkill` loads skills. |
| A workflow's `skills:` naming the old name | Inlines the replacement's instructions, or each skill of a whole-bundle replacement; a replacement that is switched off refuses the run with the move named. |
| A workflow's `skills:` naming a bundle that holds a stub | A component merged into another member of the same bundle is dropped, since its replacement is inlined as a member. A component moved to another bundle is replaced by what it moved into, judged by that skill's own switch. A component whose replacement is not installed refuses the run, naming where to get it. A retired component, or one whose chain ends at a retired stub or comes back on itself, is left out with a notice. |
| The chat's skill inventory | Lists the old name once, under moved names, rather than as a second skill. |
| `biorouter skill list` | Marks a moved row with an arrow and the name it moved into. |

### Where the replacement is not installed

The stub is an ordinary pointer with a switch of its own, and nothing is
carried. A workflow naming it, or naming a bundle that holds it, is refused
with the replacement named and where to add it, and `loadSkill` and
`setSkillEnabled` say the same in one line. When the chain passes through other
stubs, the line names the last target, the one that is missing. A
`<bundle>/<part>` target is quoted as written, never as a skill name, since
`<part>` may be a folder: `'old' has moved into 'crispr/crispr-perturb', which is
not installed here. Open Skills, choose Browse, and add the 'crispr' bundle.`
When that bundle is installed but holds no such member, the line says the copy
here does not include it and to add the bundle again for its newest version,
rather than to add a bundle that is already there.

A chain that ends at a retired stub, or comes back on itself, has no
replacement anyone could add, so nothing is advised: `loadSkill` and
`setSkillEnabled` say where it leads and use the stub as it is; a workflow
naming it is refused, quoting the retired stub's own description when there is
one; and a workflow naming a bundle that holds it runs without it and says so,
as it does for a retired component.

### Retired names

A retired stub never resolves: its frontmatter names no target, so the app
cannot tell where, if anywhere, its content went. A catalog row may still
record a `source.content_moved_to`, which no installed stub carries: the
retired row `develop-biorouter-extension` records
`builtin:develop-biorouter-extension`, a shipped skill of the same name, which
serves the name because a live skill beats a stub. A choice saved under a
retired stub decides only its own pointer, whose text names
an alternative, and `loadSkill` returns that text behind a line saying it is
retired. A workflow that names a retired skill is refused, quoting the stub's
own description. A workflow that names a bundle holding a retired component
runs without it and says so: its publisher removed the content, which is what
deleting the folder would have done, and there is nothing to install that would
bring it back.

### One sentence, shown on every surface

`Redirect::notice` writes it, for example
`'taste-skill' has moved into 'frontend-design', so 'frontend-design' is used in its place.`
It appears in tool results, the rendered workflow skill block (which asks the
model to mention it to the person once, so the workflow can be updated), the
refusals, the target tab's change notice from `workspace_set_tools`, and the
terminal. The Skills page and the composer's Skills list show one muted line
when a saved choice was carried.

### Removing a stub keeps what it carried

A carried choice lives as long as the stub that carries it. So every removal
through Biorouter (Settings, `biorouter skill remove`, `removeSkillPackage`)
goes through `skill_package::remove_keeping_choices`, which first writes each
choice the stub was carrying under the replacement's own name: in every chat
that saved one, sub-agent chats included (each holds its own copy of its
parent's choices, read while it runs or is prompted again), inside the
housekeeping scope so no chat moves under Last activity, and in
`skills-config.json`. Removing a bundle that held a moved component, or a stub
in the middle of a chain, is handled the same way. The plain removal,
`skill_package::install::remove_dropping_choices`, is private to the core crate,
and a source census (`only_the_removal_door_calls_the_plain_remove`) counts
every use of it, and of `remove_in`, by name, so a door that imports it and
calls it bare fails as surely as a qualified call.

The sweep is best-effort: a chat whose choices cannot be read or written is
skipped, the removal goes ahead, and the daemon's log names it.
`removeSkillPackage` reports to the model only what concerns its own chat and
the machine-wide list, never another chat's id or how many chats were
pinned, because the sweep reaches private chats. The Settings route writes into
chats the caller does not name, private ones included, with the daemon secret
alone, as an extension uninstall's roster prune does; each write only restates
what the chat already resolved to, so no chat's effective skills change.

Nothing is pinned when a stub goes in any of these ways, because nothing runs to
do it: a stub deleted by hand; a stub inside an extension's skills folder when
the extension is uninstalled (the catalog's stubs install into the skills
folder, not an extension's); and a package update that no longer ships a stub
folder, since an install replaces the package as one unit. The catalog never
ships such an update: a superseded name keeps its stub.

### One name, one meaning

A live skill always beats a stub of the same name, whatever the root order, so
a stub can never redirect a name that has live content. The importer refuses to
install a live skill under a name an installed stub carries, unless the install
replaces the very package that holds the stub (an update or a reinstall), and
names the stub's location so the person can rename the new skill or remove the
stub first.

### Why the stub, and why components carry no aliases

A name with no stub cannot be resolved: a folder deleted from a bundle leaves a
saved choice that names nothing, which is how a chat silently lost a skill
before this. So a superseded component keeps its folder, holding the generated
stub, and its name is never reused. The importer keeps component folders and
drops other files at a bundle's root, so the stub survives a marketplace
install.

⚠ **This is not yet true of the components the catalog has already
superseded.** The 13 components superseded before this rule had their folders
deleted, and the catalog side (biorouter-skills' `write-stubs.mjs` and
`check-catalog.mjs`) does not write component stubs yet. Until each of those
bundles ships a release that brings the stubs back, a choice saved under one of
those 13 names still names nothing, and a chat that saved one silently loses
the skill as before.

Components carry no `aliases` (B1 rule 10), and this holds for W53, W63 and
W77. The redirect lives on the old row, never on the replacement, for three
reasons:

1. The old bundle is the only thing the person is sure to have installed. A
   component that moved to another bundle cannot be found through an alias on
   a target in a bundle that is not installed.
2. A stub folder survives the importer; a redirect file at a bundle's root
   would not.
3. One format serves top-level items and components, and a name keeps exactly
   one owner.

So W77's "old names as aliases" for the prefixed generic names and the
single-bundle pipelines becomes the same thing: each old component name is a
superseded row with a stub, never an alias on the new row. Top-level items keep
`aliases` for BAAM search, which the app does not read.

An old full copy installed before its stub was released keeps loading its old
text until it is reinstalled, because the registry cannot tell the app that an
id moved.

A stub whose name is also an installed bundle's name is not a redirect, because
a choice naming that word has always meant the bundle.

A redirect is honoured from any installed `SKILL.md`, so it is as trustworthy
as the package that installed the stub, whose text already tells the model to
load its target. It grants nothing the model could not already do with
`setSkillEnabled` in its own chat, and every carried choice is shown. One
narrow case follows from it: a stub installed under a name a chat still has a
stale `add` for (a name whose skill was removed earlier, normally pruned by
that removal) carries that `add` to the stub's target.

## Hot-loading: a skill installed mid-conversation

`SkillsClient` used to discover skills in its constructor and hold that map for
the life of the process, so a skill installed afterwards could never become
loadable in an existing chat. It now reads the process-global catalog on every
access, and a refresh reaches **every live conversation at once**.

The catalog rescans when any of these changes:

* the **root set** — recomputed on every read, because installing an extension
  adds a root;
* the **modification time** of any root or any bundle directory. Bundle
  directories are watched as well as roots because creating
  `<bundle>/<child>/` bumps the bundle's mtime and not the root's; or
* the **`PROVENANCE.md` path** of every skill and every bundle, whether or not
  the file exists yet. A record copied by hand into an installed skill's own
  folder bumps only that folder's mtime, which no rule above watches, so the
  skill showed no "Show provenance" until something else changed the root
  (#575). A record that appears or disappears is a change at any mtime
  granularity.

⚠ mtime has one-second granularity on some filesystems, so a write in the same
second as the last scan can be missed. Every change BioRouter makes itself calls
`skill_catalog::invalidate()` or `refresh()`, which closes that window. It stays
open only for a write by another process — `biorouter skill install` at a
terminal — and the interface's explicit refresh covers that: the composer's menu
asks the daemon to rescan each time it opens.

## Reacting to an extension install (`catalog:changed`, #112)

Installing an extension can add a whole skill root, so both halves of the
interface subscribe to the machine-wide inventory-changed event:

* **Rust** — anything that changes skills on disk calls
  `skill_catalog::invalidate()` (drop the snapshot) or `refresh()` (rescan and
  publish). That is the entry point for a `CatalogChanged` subscriber.
* **Renderer** — `useSkillCatalog` listens for the `catalog:changed` `window`
  event and rescans.

⚠ **The renderer keys off `revision` and reads nothing else from the payload.**
The event carries a `skills[]` list, and a consumer that repaired its inventory
from that list rather than refetching would drift the first time two events
raced. A monotonic revision that has advanced means "you are stale"; the answer
to being stale is to refetch.

⚠ **Only the newest read answers.** `useSkillCatalog` numbers every read it issues
(the first one, a chat switch, a rescan) and commits an answer, a failure or the end
of `loading` only if it is still the newest. Without that, the read for the chat the
hook served before could land after the next chat's and replace its view, and the
composer's Skills list would show the old chat's skills, then correct itself. A
write made through `setEnabled` is not a read: it serialises through its own queue
and commits the daemon's answer to the write it made.

## The HTTP surface

All three require `X-Secret-Key`, like every other route.

| Route | What it does |
|---|---|
| `GET /skills/catalog?session_id=&refresh=` | The catalog, composed for one conversation. Omit `session_id` for the machine-wide view a new chat would start with. |
| `POST /skills/session` | `{ sessionId, add[], remove[] }`. Persists the deviation and returns the catalog **read back after the write**, so the caller renders confirmed state rather than its own guess. |
| `POST /skills/refresh` | Rescan unconditionally and publish. What an install calls. |

There is deliberately no `X-User-Action` gate. Proof-of-user exists for raises
the *model* must not perform alone; enabling a skill in your own chat grants
nothing the machine-wide catalog did not already hold, and requiring the proof
would break browser access outright, since `biorouter serve` installs no digest
(see [serve decisions](../deployment/serve-decisions.md), SD-1).

**A skill row says where it stands with BAAM.** `CatalogSkill.baam` and
`CatalogBundle.baam` carry a summary for a folder in Biorouter's own root that
holds a BAAM receipt: its registry id, shape, installed version, whether
automatic updates are on, and the last update run's state and available version
(`skill_package::update::summaries`, read during the scan). The Skills page uses that registry ID to match installed rows to marketplace listings and display their versions and state. A bundle member's summary is on its bundle. The update routes
themselves (`/skills/updates/*`) and the person gate some of them carry are in
[Automatic updates for BAAM skills](skill-updates.md#the-http-routes). An update
run invalidates the catalog and publishes a skill change, so every window reads
the new files at once.

## The rule the interface is held to

**A switch shows confirmed backend state, never local intent.** The composer's
per-chat branch once wrote a `Map` in React state and raised a green toast
saying the skill was "enabled for this chat" — no request, no write, no catalog
refresh, no live agent. The switch moved, the toast was green, and the next turn
saw exactly what it saw before.

So: the toggle is optimistic for one frame, then replaced by the daemon's
answer; a refusal restores the previous catalog and raises an **error** toast
carrying the daemon's own words; and no success toast is raised on a failed
write. The refusal message travels back in the mutation's *result* rather than
in hook state, because a caller reading it from hook state reads its own stale
render closure — which is how every failure once reported "The change was not
saved." with the reason dropped.

## What the Skills page shows and protects

The **Skills** page groups owned items under **Yours**. Personal includes your own skills. Expand **Local** for installed items, extension sources and **Built into Biorouter**. Open a bundle's details to see its members. Keep the source visible when an item comes from a project or another agent.

⚠ **Two kinds of skill have no Delete control.** One Biorouter ships and
re-seeds on every start, and one an installed extension supplies. In both cases
the delete would succeed, toast, and be silently undone. That is the lesson
`BUILTIN_SKILL_NAMES` was originally written for, applied to a second case the
list never covered.

A BAAM item also shows its version, its update state in an InfoTip, and, when
an update waits for the person, the row's action and **Keep my version**; its
menu holds Check for updates, Stop or Resume automatic updates and Restore
previous version. See [Automatic updates for BAAM skills](skill-updates.md#surfaces).

Deleting goes through the importer's remover
(`POST /skills/packages/remove`), which renames the directory aside before
deleting it. The root it deletes under is chosen from
`skill_catalog::roots()` — a path a caller invents matches nothing and is
refused, which is what makes it safe for this handler to cover
`~/.claude/skills` and a project directory as well as Biorouter's own.

## What a built-in skill is served from, and the files it ships (J-P01)

A built-in skill lives in the source tree under
`crates/biorouter/src/agents/builtin_skills/<skill>/`, and the binary carries
that whole folder: each `SKILL.md` through the `BUILTIN_SKILLS` and
`KNOWLEDGE_SKILLS` tables in `skills_extension.rs`, and every file through one
`include_dir!` in `skills_extension_assets.rs`.

**Supporting files are text in the skill, not files on disk.** Every file under
`<skill>/references/` is appended to the skill's body under "Shipped supporting
files", one heading per file in path order, whenever the skill is served from
its seeded place or from the in-memory fallback. Shipping a page is adding the
file: no table lists it and no digest pins it. The seeder still writes one
`SKILL.md` per skill and nothing else, so no new file or folder appears under
`~/.config/biorouter/skills/`.

**The budget.** Tests in `skills_extension_assets.rs` hold every built-in skill
to these limits:

| Limit | Value |
|---|---|
| Lines in `SKILL.md` | at most **500** (the longest measured 444 on 2026-12-03) |
| One supporting file | UTF-8 text, at most **64 KiB** |
| All supporting files of one skill | at most **256 KiB** |
| Where supporting files sit | under `references/`, since a file anywhere else is never served |
| Executable files | none: no `.sh`, `.py` or `.js` file and nothing that starts with `#!` |

⚠ `include_dir!` sees an edited file on the next build, but a file added since
the last build is not seen until the crate rebuilds for another reason. A clean
build, which CI and a release are, always sees it, and
`the_embedded_skills_match_the_source_tree` fails on a stale incremental build.

**A built-in skill at its seeded place is served from the binary.** There is no
read-only skills folder: the agent's shell can write to
`~/.config/biorouter/skills/`, because the shell sandbox
(`BIOROUTER_SHELL_SANDBOX`) is off by default. So discovery does not trust the
file there. A skill read from `<root>/<skill>/`, or from `<root>/<bundle>/<skill>/`
for a bundled one, is served from the text this build ships whatever the file
says, and the next start puts the file back. For a changed body and a copy
whose frontmatter renamed it, the shipped text is served in place of the file,
and a file that differs from it is logged once. A folder whose name differs
from the seeded one only in case is the same folder on a filesystem that folds
case and a folder of its own on one that does not, so it is served from the
binary only while its file still names the built-in skill; a skill with a name
of its own there loads from its file. A folder elsewhere in that root whose
frontmatter claims a built-in skill's name is not a seeded place: it is read
from its own file and loads like any other skill (see
[The five roots](#the-five-roots-in-override-order)).
This covers the skills in the two tables above; a skill another part of
Biorouter seeds for a person to edit is not one of them.

**Seeding never follows a link.** The skills root, the bundle folder, each
skill's folder and each `SKILL.md` are checked before anything is written. A
link at any of them is refused with one log line and left as it is, its target
untouched, and a linked root or bundle folder stops the seeding below it. A
changed `SKILL.md` is replaced by a staged file renamed over it, so a hard link
to a file outside the folder is replaced rather than written through. Two
limits: a link made between the check and the rename is not caught, and the
folders above the skills root are not checked, because a linked `~/.config` is
an ordinary setup.

Tests: `cargo test -p biorouter --lib -- builtin_skill_assets`, plus
`a_shipped_skill_at_its_place_is_always_served_from_the_binary`,
`a_hand_made_folder_that_claims_a_shipped_name_loads_as_any_skill_does`,
`a_skill_of_its_own_in_a_case_variant_folder_loads_as_written`,
`seeding_never_writes_through_a_link_in_the_skills_folder` and
`shipped_supporting_text_is_delivered_by_both_load_paths` in
`skills_extension.rs`.

## What the model sees, and why it carries provenance (#168)

`skills__searchSkills` returns a projection of the same catalog, one object per
skill. Alongside `name`, `description` and `bundle` each row carries:

| Field | Meaning |
|---|---|
| `builtin` | Biorouter seeded this skill and re-seeds it on every start. Same answer as the `builtin` on a catalog row. |
| `source` | The kind of root it was discovered under — `biorouter`, `extension`, `claudeHome`, `agentsHome`, `project`. |
| `extension` | The owning extension's directory name. Present only when `source` is `extension`. |
| `removable` | Whether `removeSkillPackage` accepts this skill at all. |
| `removalTarget` | The exact name to pass to `removeSkillPackage`. Present only when `removable`, and for a bundle member it is the **bundle**, not the skill. |

⚠ **These are derived from the catalog, never from a second list of names.**
`builtin` is `is_builtin_skill_name` — the very predicate the removal preflight
asks — and `source` comes from `skill_catalog::roots()`. A hand-maintained copy
is the thing that drifts.

The projection used to stop at `bundle`, which left a caller no way to tell a
package it may uninstall from one Biorouter ships or an extension supplies. Since
`removeSkillPackage` validates the **whole** batch before removing anything, a
single shipped name rejected all of them — and the rejection named one offender,
so the only route to a valid batch was to re-send it once per offender. It now
reports every rejected target grouped by reason **and** the targets that would
have been removed, so one retry is enough. The all-or-nothing semantics are
unchanged: a batch with any bad name still removes nothing.

`removable` is false for everything outside Biorouter's own skills root, because
that is the only root `removeSkillPackage` deletes under. An extension's skill is
uninstalled by removing the extension.

## How a query is matched

`skills__searchSkills` with no `query` pages the catalog alphabetically. With a
query it **ranks** the skills this conversation has enabled, through
`catalog_search::rank` — the same matcher behind `searchMarketplaceSkills` and
`search_marketplace_extensions`, whose module doc is the specification:

- A skill is returned when it matches **any** word of the query, not all of
  them. Skills matching the most words come first; ties go to where a word
  matched — the skill's name, then its bundle's name, then its description —
  and then to alphabetical order. A skill holding the whole query as written
  outranks all of those.
- A word under three characters matches whole words only, so `r` finds the R
  language rather than every word with an r in it. Filler (`for`, `about`,
  `skill`) is dropped, and a plural falls back to its singular.
- A word matches **inside** a longer word only when it is four characters or
  half that word: `omics` finds `transcriptomics` and `rna` finds `scRNA`, but
  `gen` no longer finds `…Agent` and `lab` no longer finds `BaranziniLab`. Three
  characters buried in a long word is a morpheme rather than a search, and on the
  marketplace catalog it returned nearly everything — `lab` matched 37 of 37
  extensions, `ing` 88 of 129 skills.
- The conversation's switches apply **first**: a skill turned off here is never
  scored, returned or counted.

A ranked page is the listing's page plus three fields. `terms` is what the query
was read as, each row adds `matchedTerms`, and a search that matches nothing adds
`guidance` — how many skills are enabled in this conversation, and to try a
shorter term or list them all. A query with no letter or digit in it is the
listing.

⚠ **The search used to keep a skill only when it contained every word of the
query.** With a ggplot skill and an R-scripting skill installed,
`R scripting ggplot visualization` returned `total: 0` — QA finding F5, which the
marketplace search had too, through different code. It now returns the ggplot
skill (three of the four words), the R-scripting skill (two), then any skill
matching one. Add a catalog search by calling `rank` with that catalog's fields,
never by writing another matcher.

The **Skills page** uses the library's local typeahead search (`components/library/search.ts`). Every typed term must match. A name prefix ranks first, then a word in the name, keywords or tags, category and description. Bundle member names are keywords. Yours and Marketplace are ranked separately. The composer's skill picker retains its own matching rules because Enable all writes every row it leaves visible.

## Debugging a skill that is installed but not usable

1. `biorouter skill list` — if it is absent, discovery never saw it. Check the
   frontmatter parses (`name:` and `description:` both present).
2. `GET /skills/catalog` — if the CLI sees it and this does not, the daemon is
   holding a stale snapshot; `POST /skills/refresh`.
3. If the catalog lists it with `state.effective: false`, read the rest of
   `state`: `machineEnabled: false` means `skills-config.json`, `session:
   "removed"` means this chat, and `sessionViaBundle: true` means the chat
   turned off the bundle rather than the skill.
4. `hiddenContext: true` means Settings → Contexts, and the skill is still
   loadable by exact name. That asymmetry is intentional. It decides
   `effective` only while `session` is `"default"`: a chat that added the
   Context has it on whatever Settings says. For a bundle member the switch is
   the **bundle's**: `knowledge-bases` is one Context row over five skills.
5. `builtin: true` — on a skill row or a bundle row — means Biorouter seeded it,
   so no surface offers a Delete, and the removal
   (`skill_package::remove_keeping_choices`) **and `install`** both refuse that
   name under Biorouter's own skills root. It is restored on
   every start, and a changed copy at its seeded place is never served (see
   [What a built-in skill is served from](#what-a-built-in-skill-is-served-from-and-the-files-it-ships-j-p01));
   disable it instead.
6. `replacement` on a row means the skill is a redirect stub and its state is
   its replacement's. `carried` names the saved choice made before the move
   that decides it: `sessionAdded` and `sessionRemoved` are this chat's choice
   for the old name, `sessionBundleAdded` and `sessionBundleRemoved` its choice
   for the bundle the old name sat in, and `machineDisabled` and
   `machineBundleDisabled` the same two in `skills-config.json`. To change it,
   name the replacement itself in a chat (`setSkillEnabled`,
   `workspace_set_tools`, `POST /skills/session`); a choice naming it wins. A
   switch on the replacement's own bundle does not: a carried choice ranks as
   the member's own entry, which beats its bundle's. `keptOffBy` on a live row
   names the bundles in `disabled[]` that keep it off machine-wide through an
   old name that sat in them; a machine-wide switch cannot clear them without
   switching the rest of each bundle on.
7. ⚠ **A knowledge skill disabled machine-wide before it became a bundle member
   is honoured but no longer reachable from the interface.** Those four were
   ordinary picker rows once, so `skills-config.json` may name one directly.
   Nothing writes that entry any more and no surface renders the member, so the
   Knowledge Context reads ON while that one skill stays out of the model's
   catalog. The entry is deliberately **not** discarded on upgrade — silently
   overruling an explicit choice is the defect, not the fix — and the terminal
   still shows and clears it:

   ```bash
   biorouter skill list          # the member shows ○
   biorouter skill enable knowledge-lint
   ```

## Related documentation

- [Automatic updates for BAAM skills](skill-updates.md): the receipt, the update engine and the `baam` summary a catalog row carries
- [Skills capability](built-in/skills.md) — the user-facing guide to what a skill is and where to get one
- [Extensions, skills, and MCP agents](extensions-and-skills-guide.md) — installing and authoring
- [Skill packages](skill-packages.md) — how a skill or package gets onto disk in the first place
- [Workspace control](../agent-loop/workspace-control.md) — `workspace_set_tools`, the model's own route to the same per-session state
