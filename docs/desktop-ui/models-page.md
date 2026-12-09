# The Models page

> **What this is.** How the desktop app's Models page (`/models`) is built: the sidebar row that
> opens it, its four sections, the status chip and check every row shares, Check all, the provider
> dialog's check before a save, what a chat's check shows, what stayed in Settings' Models tab, and
> the guard that keeps every sentence pointing at the page.
> **Status:** Current (models page design PRs 2, 4, 5 and 6).
> **Audience:** contributors working on the desktop renderer, the provider catalog or the model
> check routes.

## Where it sits

The page is the last row of the sidebar's Components list, after Applications:
`{ path: '/models', label: 'Models', icon: ENTITY_ICONS.model }` in `AppSidebar.tsx`. The glyph is
the Brain every model chip already uses, so the row and the chips name one thing one way. The
route is `models` in `App.tsx`, and `View` gains `'models'` in `utils/navigationUtils.ts`.

`components/models/ModelsView.tsx` sits on `MainPanelLayout` and `PageHeader`, like Skills and
Knowledge. The 44px band holds:

- **Check all**, the one primary button, which becomes **Stop** while any check the page started
  runs, and Stop stops every one of them;
- a `⋯` menu with **Add custom provider…** (the catalog's own dialog) and **Open provider
  documentation**.

## Sections

Each section is a `SettingSection` over rows that read apart by air and the hover wash.

| Section | What it holds | Component |
|---|---|---|
| **In use** | New chats (the default model), Default worker model and Crew task model, each with **Change…** | `InUseSection.tsx`, which mounts the rows moved from Settings unchanged |
| **Chat models** | The provider catalog in `page` mode: the Local, Institutional and Public tabs, the Llama Server and Ollama cards, the AI agents group, and at the end of the Local tab a **Downloaded models (n)** disclosure holding `LocalModelInventory`, where a model file that does not match the published one says so and offers **Download again** | `ChatModelsSection.tsx` |
| **Decision models** | One row per installed decision model, and a row for each Clef model on Llama Server whether or not it is downloaded (**Download** naming its size and its fit for this computer when it is not; "Reads images" and a `⋯` menu with **Delete**, plus **Download again** when its files do not match the published ones, when it is), **Install…** (which opens `DecisionModelInstall` in place, with the Clef downloads) and a line saying a chat's monitors are chosen in that chat's Monitors dialog | `DecisionModelsSection.tsx` |
| **Speech models** | `SpeechModelSection` with its link to the Dictionary page; each installed model's row carries its chip and **Check** (the section's `rowSlot`), and a model that is not installed has **Install** in their place | `settings/models/SpeechModelSection.tsx` |

Decision models are counted toward a chat's tier (DR-33), so which ones a chat uses stays in that
chat. The section offers no switch.

## A row

A row has its name, the address its saved key goes to, a status chip and one **Check**.

- **The address** is `ProviderLine` (`components/models/ProviderLine.tsx`), drawn from the
  daemon's `ModelRow.destination`: the host in muted ink (`api.openai.com`), then, only when the
  address is not the provider's default, one plain warning line ("Sends your key to
  proxy.example.org, not api.openai.com."). A custom provider whose key belongs to another
  provider gets "Sends the key saved for Anthropic.". The warning is in ink, never red (design.md
  9.14). A target that sends no key anywhere a person names (a coding agent's own CLI, a speech
  model) draws no line.
- **The tier and institution** come before the address where no catalog tab says them:
  `tierWords` (`components/models/tierWords.ts`) reads "Public", "Private · UCSF", "Private · On
  this machine" or "Private" from `ModelRow.tier`, `institutions` and `local`. A decision model
  row shows them on its line (`RowLine`'s `showTier`); a Chat models row takes them from its tab
  and institution heading. "On this machine" is for a private local row only: a cloud tag served
  through a loopback Ollama is local and Public.
- **Check** starts a check of that one row at once, because the row already shows where the key
  goes and the click is the person's. A row whose line warns asks once more first: the row opens
  in place to its name with the tier words ("Anthropic · Public"), the warning, and **Check
  anyway** and **Cancel**, with Cancel focused so Enter does not send by accident (`needsConfirm`
  and `CheckConfirm` in `ModelRowControls.tsx`).
- **No Check** for a row that is not set up, one that is being checked, or a reduced row (below).
  A row that is not set up keeps its catalog action, Configure.

In the Chat models section the decoration arrives through `ProviderCatalog`'s `decorateRow`: the
line under the row's name, the chip and Check in the row's slot, and the inline confirm under the
row. The catalog draws nothing extra in `settings` or `onboarding` mode.

## One status vocabulary

Every row's chip (`ModelStatusChip.tsx`) is a `StatusPill`: words plus a glyph in neutral ink.

| State | Chip |
|---|---|
| Not set up | the idle dot |
| Not checked | the info dot |
| Checking… | the live dot; the row's progress, from the newest of the page's jobs that holds the row, names the step |
| Works | the success dot |
| Limited | the warning dot |
| Signed out | the warning dot (a coding agent installed but not signed in) |
| Needs attention | the transcript's failed glyph, in ink |

The chip is the trigger of a footer card (`bottom_menu/FooterCard`), so it behaves as every readout
in the app does: a hover previews the card after 300 ms, a click pins it, Escape or a press
outside closes it. The card lists the last check's steps with an outcome glyph and one line each,
when the check ran ("Checked 5 minutes ago"), the fix for the first failed or warned step, and
**Check again**, which goes through the same `onCheck` as the row's button, so a warning line still
asks first.

## Check all

**Check all** always opens a popover first (`CheckAllPopover.tsx`), because one click sends a key
to many addresses and costs a little on each paid provider:

- one checkbox per set-up target, checked each time the popover opens, with its name, its tier
  and institution, its address and any warning line ("Private · UCSF · versa.example.edu"). The
  list is flat, Public, institutional and local rows together, so each item says its own tier;
- the cost line, "Sends one short request to each paid provider checked (about 300 tokens each).";
- a **Left out** list for the rows the daemon left out of a page check
  (`left_out_of_check_all`), each with its reason: a local model answering a chat, a Llama Server
  model that is not loaded, or a private row on a browser without private standing;
- **Check** and **Cancel**, with Cancel focused.

Check posts the ids still checked, never "everything". The popover stays below the 44px band and
scrolls inside a short window.

## Where the rows come from

`useModelChecks.ts` is the page's one source of truth. It reads `GET /models/status`, then reads it
again when the catalog feed reports a `models` change (or a truncated feed), when one of the
page's own jobs ends, and every 2 s while a row shows Checking… for a check the page did not start
(a chat's or a terminal's). A newer read always wins over an older one.

The page keeps a **list** of the jobs it started, not one. The daemon runs jobs side by side, so a
row's **Check**, a **Check again** or a provider dialog's save while Check all runs starts a second
job beside the first. Each running job is read back every 750 ms until it ends; a row shows the
progress of the newest job that holds it; the band shows **Stop** while any job runs, and Stop
cancels every running job. If one of them could not be stopped, the band's error note says so and
**Stop** stays while that job runs. The ended jobs are kept for their results, the newest eight of them.
With one slot, a row's Check during Check all replaced the first job: its other rows lost their
Checking… chips, and Stop cancelled only the second job while the first went on sending keys.

⚠ Every `/models/*` request carries `userActionHeaders()`. Without the proof a private row comes
back **reduced**: no address, no Check, and in place of the address the line "Check it from the
Biorouter app, or run `biorouter models check <id>` on the server". The routes and the reduction
are PR 1's ([model setup design](../providers/model-setup.md#what-pr-1-built)).

## Saving a provider

The provider dialog (`ProviderConfiguationModal.tsx`) shows `ProviderLine` under the address
field. `addressLine.ts` reads the typed address the way the daemon reads a saved one
(`displayHost`, `namesAHost`), so the warning line follows every keystroke.

Its save keeps the order it always had: a live check of the candidate values, then the write.
When the check could not reach the address (`CheckProviderResponse.unreachable`, a 200, where a
rejected key is a 422), the submit handler throws `UnreachableProviderError` before anything is
saved, and the dialog's error says so ("Couldn’t reach OpenAI") and offers **Save anyway** and
**Try again** in place of its usual advice. Save anyway passes `{ saveAnyway: true }` and saves
without the check; an ordinary save never passes it.

After a save in the provider dialog, or a custom provider created or edited, the page starts the
same check job a chat's setup ends in, for that provider (`savedProviderTarget` in
`ModelsView.tsx`), and the row moves through Checking… to its result. That check asks nothing
more: the dialog showed the address and its warning line beside the field the person saved.

## One list of setup fields

The first setup and a second account of the same provider ask the same questions, in the same
places, with the same values. One list owned by the daemon decides them:
`crates/biorouter/src/providers/setup_fields.rs`.

- **What a field carries.** Its key, its kind (secret, address or setting), whether it is
  required, its place (Main, Advanced or Hidden), a default that is filled in as a value, and a
  placeholder that is only a hint.
- **The placement rule.** A required field with no default goes above the fold. Everything else
  goes under Advanced, prefilled where a default exists. When nothing is above the fold, every
  field shows open (AWS Bedrock's profile and region). A field that is sealed but never asked is
  Hidden: Versa API Azure's deployment name.
- **Required fields with a default sit under Advanced** (decision P-7). OpenAI's host and base path
  and Anthropic's host were above the fold. Both forms now ask for the key only.
- **Where it reaches the page.** `GET /config/providers` annotates each key with its `place` and
  `placeholder`, so the first setup (`DefaultProviderSetupForm.tsx`) and the Versa card
  (`InstitutionalSetupCard.tsx`) read the defaults from the daemon. The account dialog
  (`ProviderProfileDialog.tsx`) reads the account's list from `GET /config/provider_profiles` and
  the documented difference line from `GET /config/setup_fields/{target}`. One component,
  `ProviderSetupFields.tsx`, draws the fold for all three. The renderer keeps no table of
  defaults or placeholders.
- **A second account differs in two documented ways.** Azure OpenAI and Databricks ask for a key
  the first setup marks optional, because the first account's sign-in belongs to the first
  account. AWS Bedrock also asks for an optional bearer token and endpoint.
- **Defaults stay implicit for an account** (decision P-3). A value equal to a default the provider
  falls back to is not saved, so the account follows the shipped default.
- **The account's own values.** A row's address line, the setup card's fields and its "address
  changed" guard read an account's own settings, never the first account's.
- **Add checks first.** The dialog runs the same candidate check as the first setup before it
  saves. The daemon builds the provider in the account's sealed candidate scope
  (`with_candidate_profile_config`): a field left empty reads the account's default, never the
  first account's value, so the key goes only to the address the dialog shows. A check that could
  not reach the address turns Save into **Save anyway**.

## Naming accounts

A provider can hold several accounts, and each one has a name the person chooses: "Lab", "Wet lab
2", "Home". The name tells two accounts of one provider apart everywhere they show.

- **The row menu.** On this page and in Settings, the `⋯` on a provider's row offers **Add another
  account**, **Rename** and, on an account's own row, **Remove account…**. First run draws no menu.
  Rename edits the name in place, like a chat's rename in the sidebar: Enter saves, Escape cancels,
  and a refused name stays in the field with the reason under it.
- **The rule.** Letters in any script, digits, spaces, `.`, `-` and `_`, 1 to 40 characters once
  the spaces are collapsed. A name is unique per provider, with case folded, across its accounts
  and its main account: "You already have a Claude Code account named Lab." The dialog and the
  row answer before they send anything, in the daemon's own words.
- **The main account can be named too** (decision P-10), from the same Rename. Until it is, it
  reads as the provider's name.
- **What a rename keeps.** The account's id (`claude_code@lab`, derived once from the first name),
  its folder, its saved settings, its chats, and the default, worker and Crew task models that
  name it. Only the label changes.
- **Where the name shows.** Every model picker reads `"<Provider> (<name>)"`, as the daemon serves
  the account's `display_name`. The model chip and the chat summary add the name after the model:
  "Claude Opus 5.5 · Lab", one rule in `accountLabel` (`bottom_menu/modelLabel.ts`). An unnamed
  main account adds nothing. A usage limit or a rejected sign-in names the account the same way:
  "Claude Code (Lab): You've hit your limit".
- **Removal.** The confirmation says what stops working. The default, worker and Crew task models
  refuse it until they are changed, and the daemon's sentence shows in the dialog. A Claude Code
  or Codex account is signed out first; when that cannot finish, the dialog offers **Remove
  anyway** (the route's 424, `may_remove_anyway`).
- **Claude Code and Codex accounts** also get **Sign in** and **Sign out…** in the menu, and their
  row reads the account's state ("Signed in as a…@example.com · Max", "Same account as Claude
  Code.") from `GET /coding_agents/accounts`. The sign-in body (`onboarding/AccountSignIn.tsx`) is
  shared by the account dialog, the row and a chat's sign-in card. Its **Sign in** opens a dialog
  holding a terminal whose program is `biorouter models profile login <account>`, started by main
  with no shell (`terminal:sign-in`); the dialog reads that one account every 3 seconds for at
  most 15 minutes. A main account has neither item. Guide:
  [Several accounts](../providers/several-accounts.md).
- **Where the names live.** `<config>/provider_profiles/names.json`, beside the account files and
  under the same lock. An older Biorouter never reads it and shows the account's id, as before.

## From a chat

A chat does what this page does through the `models` capability
([Model setup](../extensions/built-in/models.md)), whose switch is in Settings > Chat >
Capabilities. Each change opens a card in the chat that names the provider, the model with its tier
and institution, and the address its key goes to. A key is typed into the card's password box,
never into the chat. On a `biorouter serve` page and in the terminal a chat reads only, and the
agent names this page or `biorouter models setup`.

A change made from a chat shows here at once, because both read the same status: the catalog feed
reports it, and the page reads `GET /models/status` again.

A check started from a chat is the same daemon job a row's **Check** starts, and its tool row draws
the same list:

- **While it runs**, the row's label is the line the check sends ("Checking 2 of 4: Versa API
  Azure, reply"). Under it, each model that has started is one line: a spinner and the step it is
  on, or its result. A check that has sent no line yet reads "Checking 4 models".
- **When it ends**, the row says what it found ("Checked 3 models · 1 needs attention", "Checked
  OpenAI gpt-4o · Works"). One model reads as its steps, the list its readout card shows here,
  with what to do under them. Several read as one line each: the status word, or what to do.
- **It is open without a click** for a `check` or a `set_up_provider`, because the person asked
  for it on a card, and the header closes it. A read of earlier checks (`models__read` `checks`)
  starts closed.
- **A public chat's result of a private model** is one line, without its steps. A model that passed
  reads "Works"; one with a warning or a failure says where to look ("Open Models > Chat models for
  details"). A check still running when the call answered says so and shows no spinner; the agent
  follows it with `models__read` `checks`.

The list is `ModelCheckList`, so the page and the chat never differ, and `ModelCheckToolSummary.tsx`
reads a result or a progress line into it. A result it cannot read is drawn as any other tool
output. The running list arrives in the progress notification's `_meta`, under
`biorouter/model-check` (`CHECK_PROGRESS_META` in `model_setup/tool_host.rs` and in
`ModelCheckToolSummary.tsx`): one entry per model with its display name, its phase, the step it is
on and its outcome, and nothing a provider wrote.

## What stayed in Settings

Settings' Models tab (`settings/models/ModelsSection.tsx`) keeps two things:

- one row, "Models now have their own page", with **Open Models**;
- the danger zone, Reset provider and model, whose `critical` button stays where
  `redIsRare.test.ts` expects it.

Links into the old sections keep working:

- `MODELS_PAGE_LINKS` in `settings/settingsSections.ts` lists every key that moved (`models`,
  `defaultModel`, `localModels`, `dictation`, `dictionary`, `dictation-history`). `SettingsRoute`
  in `App.tsx` redirects a link with one of them to `/models?section=<key>` (or `/models` for the
  tab itself), and the page scrolls to and washes that section, as Settings does. The moved
  sections kept their DOM ids. ⚠ Never drop or rename a key there: callers already pass them.
- The page's own sections have keys too, `chatModels` and `decisionModels` (`MODELS_PAGE_SECTIONS`),
  and the settings registry names every key in its table of places
  (`crates/biorouter/src/settings/registry.json`), so a chat can say where a model setting lives.
- `?section=localModels` opens the Local tab with the Downloaded models disclosure open.
- The main process sends `set-view` `models` for **Switch Model…** in the application menu and for
  the dictation-anywhere settings link (`main.ts`); `App.tsx` turns a section into
  `/models?section=…`.
- `ConfigureProvidersRoute`'s Back goes to `/models` when there is no `returnTo`.

## The copy rule

Every sentence that sent a person to Settings' Models tab (written with `>`, `›` or `→`, as an
HTML entity or in bold Markdown) for a model, a provider key, the default worker, Crew tasks or a
speech model now names its place on the page: **Models > In use**, **Models > Chat models**,
**Models > Decision models** or **Models > Speech models**. That covers the daemon's refusal texts,
the CLI's hints, the interface, the docs, the website, the landing pages and CLAUDE.md.

`components/models/modelsCopyGuard.test.ts` runs `git grep` over the tracked tree and fails on any
line that names the old place, except:

- a line about the danger zone, which stayed in the tab (the line itself or the line before it
  says "danger zone");
- the records of what shipped: `docs/history/`, `docs/releases/notes/` and the dated release
  reviews (`docs/releases/v<version>-*.md`);
- test fixtures, which hold exported transcripts;
- the design of the move, `docs/providers/model-setup.md`.

## On a `biorouter serve` browser

The Chat models section uses the provider routes as the Settings catalog does
(`providersAreHostManaged()` decides). Rows the caller has private standing for check as on the
desktop. A private row on a page whose operator's model is Public comes back reduced (see "Where
the rows come from") and Check all lists it under Left out.

## Installing and signing in

A coding agent that is not installed shows its install command with **Install** beside **Check
again** (`InstallButton` in `onboarding/codingAgentControls.tsx`). The button runs main's own entry
for the CLI (`dep:install`), and it is drawn only when that entry's command is the one the row
shows and main started the daemon (`BIOROUTER_LOCAL_BACKEND`), so what the row shows is what runs,
on the computer the daemon runs on. A `serve` page or an external backend shows the command alone.
After the installer ends, the row checks again. An installed row keeps **Update**.

A chat reaches the same installs through `models__change install` and `sign_in`, which open a
step card (`components/models/ModelStepCard.tsx`): the same command from main, an **Install**
button under the same rule, **Open in terminal** for a command that needs `sudo`, **Open the
download page** for Ollama on macOS and Windows, and **Not now**. A sign-in card draws the coding
agent's signed-out body. The card follows WI-17 as a Crew step card does: buttons only while the
daemon waits on it, one fixed line once read back. Ollama models download through the daemon's
`POST /ollama/pull` (`pullOllamaModel` in `utils/ollamaDetection.ts`), the one pull path.

## What is left for later

- **Fix…, Details… and Sign in…** are reached through the chip's card (its fix and Check again),
  not as separate row buttons.

## Files

| File | Role |
|---|---|
| `ui/desktop/src/components/models/ModelsView.tsx` | The page, its band and the order of its sections; `savedProviderTarget` |
| `ui/desktop/src/components/models/InUseSection.tsx` | New chats, Default worker model and Crew task model |
| `ui/desktop/src/components/models/ChatModelsSection.tsx` | The catalog in `page` mode and the Downloaded models disclosure |
| `ui/desktop/src/components/models/DecisionModelsSection.tsx` | Decision model rows and Install… |
| `ui/desktop/src/components/models/ModelRowControls.tsx` | A row's line, chip and Check, and the inline confirm |
| `ui/desktop/src/components/models/ModelStatusChip.tsx`, `ModelCheckList.tsx` | The chip, its readout card and the step list the card and a chat's check row share |
| `ui/desktop/src/components/models/ModelCheckToolSummary.tsx` | A chat's check: the row's label, its meta and the list, from a result or a progress line; `ToolCallWithResponse.tsx` mounts it |
| `ui/desktop/src/components/models/ProviderLine.tsx`, `addressLine.ts` | Where a key goes, for a saved row and for a typed address |
| `ui/desktop/src/components/models/tierWords.ts` | A row's tier and institution in a few words |
| `ui/desktop/src/components/models/CheckAllPopover.tsx` | Check all's list, cost line and Left out |
| `ui/desktop/src/components/models/useModelChecks.ts` | Status reads, the page's jobs and their progress |
| `ui/desktop/src/components/models/copy.ts`, `models.css` | The page's words (tests import them) and its geometry |
| `ui/desktop/src/components/settings/providers/modal/subcomponents/handlers/unreachable.ts` | `UnreachableProviderError` |
| `ui/desktop/src/components/settings/providers/modal/subcomponents/forms/ProviderSetupFields.tsx` | The fold every setup form draws, from the daemon's setup fields |
| `crates/biorouter/src/providers/setup_fields.rs` | The one list of setup fields, its placement rule and the account differences |
| `crates/biorouter-server/src/routes/setup_fields.rs` | `GET /config/setup_fields/{target}` |
| `crates/biorouter/src/providers/provider_profiles.rs` | Account names (`names.json`), the name rule, uniqueness, the id derived from a name, rename |
| `crates/biorouter-server/src/routes/provider_profiles.rs` | The account routes, `POST /config/provider_profiles/rename` among them |
| `ui/desktop/src/components/settings/providers/accountName.ts` | The name rule and the taken-name sentence, answered before a request |
| `ui/desktop/src/components/settings/providers/subcomponents/ProviderRowMenu.tsx`, `AccountRenameInput.tsx` | A row's `⋯` menu and its in-place rename |
| `ui/desktop/src/components/settings/models/ModelsSection.tsx` | Settings' Models tab: the link row and the danger zone |
| `ui/desktop/src/components/settings/settingsSections.ts` | `MODELS_PAGE_LINKS`, `modelsPageRedirect`, `resolveModelsPageSection` |

## Tests

- `cd ui/desktop && npx vitest run src/components/models src/components/settings/models src/components/settings/settingsSections.test.ts src/components/settings/providers src/components/BioRouterSidebar`
- `components/models/modelsPage.browser.test.tsx` (Chromium, against the compiled stylesheet): a
  row rests on a transparent 1px border with no line above it, the chip's card peeks after the
  hover delay and pins on a click, nothing runs past the column at the 721px window floor at the
  three Text sizes, and the Check all popover stays below the band and scrolls in a short window.
- `components/ToolCallWithResponse.modelCheck.test.tsx`: a chat's check row, finished and running.
  `components/modelCheckToolRow.browser.test.tsx` (Chromium): the list shows without a click,
  every word stays inside the well in the chat column and in the narrowest pane at the three Text
  sizes, the well is one fill with no lines, and a failed model's glyph is ink.
- `components/models/modelsCopyGuard.test.ts`: the copy rule above.
- `settings/providers/accountName.test.ts`, `ProviderProfileDialog.test.tsx` and the account menu
  block of `ProviderCatalog.test.tsx`: the name rule, a taken name, Rename in place and Remove;
  `bottom_menu/modelLabel.test.ts`: the chip's account suffix.
- `cargo test -p biorouter-server --test provider_profiles_routes`: create, rename and remove need
  a person, a taken name is refused with the dialog's sentence, and a private account's settings
  are withheld without private standing.
- `ProviderConfigurationModal.unreachable.test.tsx` and `DefaultSubmitHandler.test.ts`: Save
  anyway and Try again.

## Related documentation

- [Model setup](../extensions/built-in/models.md): what a chat can read and change, and its cards.
- [Model setup design](../providers/model-setup.md): the design this page follows, and what each
  pull request built under it.
- [The provider catalog](provider-catalog.md): the Chat models section's tabs, rows and dialogs.
- [Decision models in the desktop app](decision-models.md): the install panel and the Monitors
  dialog.
- [Shared controls](shared-controls.md): hover peeks, click pins, and the footer card.
- [Settings visual vocabulary](settings-visual-vocabulary.md): the section and row anatomy.
- [Sidebar chat list](sidebar-chat-list.md): the sidebar the row sits in.
- [Narrow windows](narrow-windows.md): the 721px window floor.
- [Dictation](../dictation/README.md): the speech models.
- [Documentation style](../contributing/documentation-style.md)
