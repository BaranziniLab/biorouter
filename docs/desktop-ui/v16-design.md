# The v16 design

> **What this is.** The layout, interactions, typography, controls and theme colors for the desktop app and the browser interface served by `biorouter serve`.
> **Status:** Current design specification, December 2026
> **Audience:** Developers and reviewers of desktop and browser interfaces

The [Biorouter design system](../../design.md#december-2026-design-foundations) calls this revision v16. A component chooses a role once. The active theme family supplies its fonts and colors, and Text size scales it. The website shares the Field fonts and the basic corner sizes.

## Finding a page

The left rail holds Home, New chat, Crew and History, followed by the component pages and Settings. Hover an icon or focus it with the keyboard for its name. New chat starts a chat (⌘T on Mac, Ctrl+T elsewhere). The first seven pages have a number, in the rail's order: ⌥⌘1 to ⌥⌘7 on Mac, Alt+1 to Alt+7 elsewhere. [Keyboard shortcuts](keyboard-shortcuts.md) lists every key. When the window is short, use **Components** for the grouped destinations. Keep policy restrictions, unread counts and accessible names when a link moves.

| Window width | Desktop layout |
|---|---|
| 1170px and up | A 64px rail and a conversation column that can dock beside the inset page |
| 815–1169px | The same rail, with the column over the page when opened |
| Below 815px | Navigation labels in the overlay sidebar |

Toggle the column with ⌘B or Ctrl+B. Drag its separator when docked, adjust it with the arrow keys or double-click to reset to 260px. The preferred width is 216–360px. Preserve 816px for a full chat and 94px for the rail and gutters, even if that means temporarily narrowing the column. [Narrow windows](narrow-windows.md) also covers the browser drawer below 930px.

**View options** shows the grouping and sort together, initially **Date · Last activity**. See [the chat list](sidebar-chat-list.md) for keyboard navigation, grouping by folder, privacy marks and rename. **Crew** on desktop uses the same column for workspace navigation. Switch out of Crew to return to the chat list. On a served browser the Crew page explains how to open the desktop app. A route change never grants access to a workspace.

## Chats and tabs

Keep the page bands aligned at 44px. In each chat pane, size tabs from the room left after the window controls and header actions. `chatGroups/chatTabLayout.ts` uses an 8px start inset, 4px gaps, 136–240px tabs and 28px controls. Reserve room for New chat where offered. If the tabs overflow, scroll within the strip and use **Show all chats** to choose any tab. The list offers **Filter tabs** at eight or more. Keep the active tab reachable through resize and keyboard navigation. Retain private markers, running state and the full accessible title when a name is shortened.

Keep user text, its fold and floating actions right-aligned within 78% of the 760px transcript. Above ten lines or 600 characters, fold the message to a 200px preview with a length hint. Reveal message actions on hover or keyboard focus without moving text or covering the preceding tool's controls. See [the composer](chat-composer.md) for attachments, the scope of a chat's tools and the footer.

[Chat summary](chat-summary-rail.md) starts closed. Use **Show summary** to dock it for an active chat. The preference follows the viewer across windows. A 280px rail needs at least 1366px in the pane after subtracting a side preview. Where it cannot dock, **Chat summary** opens the same information in a popover. Keep the pane's draft, scroll position, stream and terminal when other panels change size or [a split becomes compact](compact-panes.md).

## Settings and Models

**Settings** is one scrolling page. Appearance holds theme and mode. Chats includes approvals, links and automatic tabs. Privacy is two one-line rows, the current model with its tier and the **Privacy tiers** switch. The full disclosure about non-private models opens from the first row's help mark, above the switch and whether the tiers are on or off. The notice that the tiers are off stays on the page. Desktop adds controls for this computer. On macOS keep at least one of the menu bar and Dock icons available.

Under **Chats → Open tabs automatically**, **Not for subagents** is the default. It keeps delegated work in the background unless a tab is explicitly requested. **Always** requests tabs for new subagents subject to the existing limits. **Never** sends notifications even for requested tabs. See [workspace control](../agent-loop/workspace-control.md#opening-subagent-tabs-automatically).

Choose **Show** by **Advanced** for max turns, tool permissions, project hints, new-chat capabilities, memory, contexts, text size and the additional options available on this device. Follow **New chats start with** links to page-specific settings. A deep link to an advanced row opens the section. Keep old section keys working and ensure collapsed content stays out of keyboard navigation.

Use [Models](models-page.md) to configure providers, defaults, local models, decision models and speech. Use **Settings → Reset** for provider reset or selective data reset. Keep those two confirmations distinct. Preserve host-only controls and the daemon's approval and privacy decisions in every layout.

## Skills, Extensions and Workflows

Each destination has its own page with a shared library layout. Use up to 960px of content width and switch to one column below 752px. **Yours** starts with Personal. Expand **Local** to see installed items and, where available, **Built into Biorouter**. Marketplace categories start with up to six entries. Use **Show all** for more. The Add menu holds creation and import actions. Select a name for details and use the row menu for other actions.

Search matches every term locally against names and metadata. Results separate your items from marketplace matches. Other pages can show matching counts and links. Keep search text and local names out of marketplace requests. A saved or bundled catalog is labelled when offline. Installing, updating and removing must still go through their existing validation, credential and confirmation flows.

- [Extensions and skills](../extensions/extensions-and-skills-guide.md) explains local files, marketplace installs and configuration.
- [Skill updates](../extensions/skill-updates.md) distinguishes ordinary Update and Update all from approving the replacement of an edited copy. Never widen a selection if the daemon lacks the selected-check route.
- [Workflow storage](../workflows/workflow-storage-and-discovery.md) covers adding a marketplace workflow, importing a file and finding saved workflows.

## Launch and recovery

The inline splash in `ui/desktop/index.html` waits 400ms before showing the outlined B1 mark on the current ground. Keep it independent of font downloads and React. A quick start can skip the splash. First-run provider setup uses the compact mark in its band. Keep the initial provider check quiet and retain an accessible busy state.

After automatic reconnection fails, **Try again** and **Quit and reopen** remain available even with the desktop column closed. Keep the reason and recovery action visible in loading, empty, error and access-refused states. Respect reduced motion, keep keyboard focus out of hidden content and distinguish a missing connection from permission to connect. Preserve the access checks in the served UI and in standalone browser pages.

### Served pages and terminal

The shared renderer uses the host's existing access rules. A [browser launch](../deployment/browser-access.md#the-access-token) can also show a standalone page before the renderer loads. Keep the missing-token and wrong-address instructions usable in either system appearance. Provide a link to continue when automatic navigation fails. Never echo a launch token into diagnostic text.

In the CLI, use the terminal's own typography and keep the empty input and keyboard hints legible at narrow widths. The separate `biorouter web` page has keyboard-operable suggestions, a message label and an announced connection status. Keep these surfaces usable without loading fonts or styles from another origin.

## Choosing a text role

Field is the default for Parchment and Roche Limit. Use Schibsted Grotesk for the interface and reading, Source Serif 4 for editorial headings and JetBrains Mono for code. Alma Mater substitutes system sans faces and reserves EB Garamond for the greeting on Home and in an empty chat.

| CSS role | Field stack | Alma Mater stack |
|---|---|---|
| `--font-body` and its alias `--font-sans` | Schibsted Grotesk, Helvetica Neue, Arial, sans-serif | Helvetica Neue, Helvetica, Arial, Arimo, Liberation Sans, sans-serif |
| `--font-heading` | Source Serif 4, Georgia, Times New Roman, serif | Same as body |
| `--font-greeting` | Same as heading | EB Garamond, Garamond, Times New Roman, serif |
| `--font-mono` | JetBrains Mono, ui-monospace, Menlo, Consolas, monospace | Same as Field |

The numbers below are size and line height in CSS pixels at scale 1, followed by weight. Tracking is zero unless specified. Use real weights, automatic optical sizing and lining figures. Align headings on their natural baseline.

| Role | Field | Alma Mater |
|---|---|---|
| Body, secondary text and labels | 14/20 400, labels 500 | Same as Field |
| Supporting text and chips | 12/16 400, chips 500 | Same as Field |
| Prose in chats and documents | 15/24 400 | Same as Field |
| Code, tool arguments and terminal | 12/20 400 | Same as Field |
| Greeting (`text-greeting`) | 30/38 400, −0.015em | 34/40 500, −0.01em |
| Page band (`text-band`) | 17/24 600, −0.005em | 17/24 500 |
| Page section (`text-section`) | 17/24 600, −0.005em | 16/22 500 |
| Card heading (`text-card`) | 16/22 600 | 15/22 500 |
| Subheading (`text-subheading`) | 19/26 600, −0.005em | 18/24 500 |
| Preview name (`text-preview`) | 15/20 600 | 15 with inherited line height, 500 |
| Markdown h1 | 21/28 600, −0.01em | 20/28 700 |
| Markdown h2 | 19/26 600, −0.005em | 18/26 700 |
| Markdown h3 | 16/24 600 | 16/24 700 |

Use sentence case and default ink for section headings. A count beside one stays muted, sans and 14px at 400. Keep h4 through h6 in sans. When front matter supplies a document title, the first h1 takes the h2 style. Keep statistics in `text-title` at 24/32, separate from greeting and document roles.

Use tabular lining digits for measured values such as counts, percentages, prices and dates. Let commas and decimal points keep their natural widths. A model name stays proportional even when it includes digits. Format actual values where they render so copying and selection still work.

[Text size](../../ui/desktop/src/hooks/useFontSize.ts) applies once to text, line heights, spacing, rows and controls. Small is 1, Standard is 1.07 by default and Large is 1.15. Keep window and pane measurements independent. Check clipping, list pitch and terminal cursor alignment at all three sizes.

## Shipping fonts offline

Keep the [desktop Field stylesheet](../../ui/desktop/public/fonts/Field.css) and [website Field stylesheet](../../landing/assets/fonts/Field.css) in sync. Ship normal and italic WOFF2 subsets locally. Keep the Unicode ranges, Source Serif 4 optical sizing and `font-display: swap`. Preserve the package license and upstream `OFL.txt` for each Field family in distributed artifacts. The package license alone omits a Source Serif credit. The upstream licenses use the SIL Open Font License 1.1.

| Face | Field source | Upstream license |
|---|---|---|
| Schibsted Grotesk | `@fontsource-variable/schibsted-grotesk@5.3.1` | [Schibsted Grotesk license](https://github.com/google/fonts/blob/main/ofl/schibstedgrotesk/OFL.txt) |
| Source Serif 4 | `@fontsource-variable/source-serif-4@5.3.2`, standard subsets | [Source Serif 4 license](https://github.com/google/fonts/blob/main/ofl/sourceserif4/OFL.txt) |
| JetBrains Mono | `@fontsource-variable/jetbrains-mono@5.3.1` | [JetBrains Mono license](https://github.com/google/fonts/blob/main/ofl/jetbrainsmono/OFL.txt) |

Bundle the [normal 500 face of EB Garamond](../../ui/desktop/src/styles/alma-mater.css) and [its license](../../ui/desktop/public/fonts/licenses/eb-garamond/OFL.txt) with Alma Mater. Keep font requests local to the packaged app or the same web origin, including under a served URL prefix. Preserve the content security policy and the isolated document preview's restriction to trusted embedded data fonts.

Render immediately with fallbacks. When the actual faces load, measure terminal cells again and redraw canvas labels. Use the same code stack in syntax highlighting, the terminal dock, the Crew sign-in terminal and graph fallbacks. Verify the rendered faces after a cold offline start and after switching families without changing mode.

## Corners and hit targets

Choose corners by function in [the shared stylesheet](../../ui/desktop/src/styles/main.css). An anchored picker with dialog semantics still takes the floating corner. A modal takes the surface corner.

| Radius | Role | Examples |
|---|---|---|
| 0 | Square ends | Active bars, progress and slider tracks, status squares |
| 2px | `--shape-inner` | Nested thumbs, small swatches, checkboxes, heatmap cells |
| 4px | `--shape-control` | Buttons, switches, radio controls, fields, chips, rows, tooltips |
| 6px | `--shape-block` | Cards, bubbles, composer, notes, code blocks, tables |
| 6px | `--shape-float` | Menus, popovers, pickers, footer cards, toasts |
| 10px | `--shape-surface` | Dialogs and free overlay corners |
| 10px | `--shape-frame` | Outer inset panels and rail |
| Full | `--radius-full` | Circular data marks, activity and context rings, system lights, spinners |

The legacy `--radius-inner` and `--radius-element` both resolve to 4px. Use `--shape-inner` for the smaller 2px corner. The container and surface aliases resolve to 6px and 10px. The website uses 4/4/6/10px and keeps its status and data dots round.

| Control | Visible geometry at scale 1 | Pointer and keyboard behavior |
|---|---|---|
| Button | 28px for compact, xs and sm, 32px for default and lg | Square icon buttons have zero padding. Only accent and critical buttons shrink to 0.98 when pressed. |
| Switch | 36×20px track, 14px thumb at x=3 or 19px, no shadow | 36×28px target. Use muted ink off and `--text-on-accent` on. Keep the visible label as the accessible name. |
| Segmented control | 28px track, 2px padding, 24px segments, 16px glyphs | Keep arrow navigation and a flat selected thumb with an inset hairline. Skip the first slide. |
| Checkbox | 16px square with a 1px control border | 28px target. Keep the native input and distinct checked and mixed marks. |
| InfoTip and toast close | 16px help glyph and 20px close control | Both have a 28px target. Check that adjacent targets do not overlap. |
| Composer and message actions | 32px for add, mic and Send, 28px for message and code actions | Keep the entire square clickable and the keyboard focus indicator visible. |

The [icon registry](../../ui/desktop/src/components/icons/app-icons.tsx) uses 1.25px non-scaling strokes on line geometry. Default to 16px, with 20px in a 40px empty tile. Status frames use an 18px square at (3, 3) with a 2px radius on a 24px grid. Preserve dashed states, circular objects, masks, brand artwork, data marks and the private lock badge.

## Alma Mater colors

Parchment is the default. Parchment and Roche Limit share neutral surfaces and orange selection at 24%. Alma Mater uses cool surfaces, navy ink, blue actions and teal selection at 18%. The family ID remains `alma-mater`.

In light mode the rail card uses navy on a cool gray frame. The light and navy variants are for comparison only. Light, Dark and System remain independent of family.

| Alma Mater role | Light | Dark |
|---|---|---|
| Native window, `--background-app` | `#F2F3F4` | `#0A1327` |
| Canvas | `#FFFFFF` | `#0A1327` |
| Default surface and card | `#FFFFFF` | `#052049` |
| Muted surface, well and fill | `#F2F3F4` | `#0D2954` |
| Strong fill | `#E6E9ED` | `#16325E` |
| Default ink and active bar | `#052049` | `#F2F3F4` |
| Muted and subtle ink | `#506380` | `#B4B9BF` |
| Action and its text | `#006BE9` and `#FFFFFF` | `#5DAFDB` and `#052049` |
| Accent text | `#086290` | `#B8E6FA` |
| Selection hue | `#16A0AC` | `#5DBFC5` |

Author both modes in [the Alma Mater theme](../../ui/desktop/themes/alma-mater.theme.mjs). From `ui/desktop`, run `npm run themes` and `npm run check:themes`. Keep generated regions intact, light before dark and utilities late-bound with `@theme inline`. Geometry and motion stay shared.

The accent badge uses a 16% wash in both modes, compared with 12% light and 16% dark in the other families. An Alma Mater critical button uses 14%. Keep the 12% reference chip, privacy labels and permission states distinct. Reserve red in controls for critical actions and invalid edges.

In Alma Mater, search keeps its fill on focus and adds a focus border and 1px inset. The composer rests on the control border. Idle textarea focus adds an accent border and 1px inset. Keep the working sweep intact. Give the selected segment an inset ink line and the unfocused off switch a 1px inset control edge. Preserve the 2px keyboard focus treatment.

Resolve native window colors, graph grounds, credibility rings and preview paper by family and mode. The [native canvas](window-scaling-regressions.md) follows the app background. Auto Visualiser documents resolve their own paper. Keep chart choices, uploaded figures, message text and exported data intact.

## Checking contrast and interaction

Run [the contrast checks](../../ui/desktop/scripts/check-contrast.mjs) with `npm run check:contrast`. Check composited colors on their actual surfaces in every family and mode, including popovers, inverted surfaces, selection, hover and press. Keep the existing limits if a proposed swatch fails. Adjust the failing color and remeasure related pairs.

- Require 4.5:1 for text and syntax on code, paper and well, and 3:1 for selected syntax, essential icons, focus edges and active bars against their wash and adjacent ground. Keep the terminal's per-slot limits.
- Check subtle borders against the app ground at 1.25:1, strong against subtle at 1.10:1 and focus against medium at 1.10:1. Check all eight avatar fills at 1.10:1 against every text ground, including muted, and ΔE00 of at least 8 between fills. Preserve the username mapping and check initials at 4.5:1.
- Exercise keyboard and pointer interaction with forced colors, reduced motion and increased contrast. Check dark popovers, mixed checkboxes and disabled and busy actions. Keep privacy disclosures, refusals and consequences of destructive actions visible.
- Use invented data in the [running desktop app](launching-the-dev-gui.md) and served renderer. Check cold start, resize, OS appearance changes, family-only changes and a second window. Record skipped platforms and browser checks separately.

## Related documentation

- [Getting started with Crew](../crew/getting-started.md) explains the workspace column and access requirements.
- [Settings conventions](settings-visual-vocabulary.md) covers settings rows, sections and controls.
- [Shared controls](shared-controls.md) covers behavior and accessibility.
- [Theme system architecture](../design/theming/theme-system-architecture.md) describes generation and token resolution.
- [Alma Mater theme tokens](../design/theming/alma-mater-theme-tokens.md) gives the full family palette.
