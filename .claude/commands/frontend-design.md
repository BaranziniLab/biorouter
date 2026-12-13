# Biorouter frontend design language

Read this before any UI change in `ui/desktop/src`. The [root design system](../../design.md#december-2026-design-foundations)
and [v16 design guide](../../docs/desktop-ui/v16-design.md) govern layout, typography, controls,
theme colors and recovery states. Keep existing platform, privacy and approval gates.

## Design philosophy

> A quiet instrument: a warm, low-chroma, flat research console. Colour is evidence, not decoration.

- **Shared patterns.** Reuse the controls in `components/ui/` and the layout rules in
  `components/Layout/`. Crew shares the conversation column on desktop.
- **One reading column, quiet chrome.** Page bands are 44px with `text-band` titles and
  28px actions. Chat and Settings use the 760px measure. Skills, Extensions and Workflows
  share the library layout up to 960px and stack below 752px of content width.
- **Navigation.** Keep the rail and column width rules in `yieldLadder.ts`. Retain labels on
  keyboard focus, a usable layout with the rail hidden, and the served browser's drawer.
  Keep chat tabs scrollable. Dock the 280px summary only by choice from 1366px of usable
  pane width. Use the same content in the popover.
- **Say it once, then hide the explanation.** A visible line is a label, a value or a state word;
  explanations go in an `InfoTip`. Errors, refusals, privacy disclosures, the consequence of a
  destructive action and empty-state one-liners always stay visible.
- **Rows, not cards.** Anything enumerable is a row list, one primary line and at most one
  secondary line. A card is for something that asks the person to act. Never a box inside a box.
- **Fills come before lines.** In-page cards, panels, buttons, chips, tabs and fields rest on a
  subtle fill with no resting outline. Lines stay on structural edges and floating surfaces. The
  one box the rule does not reach is the composer card (see below).
- **One job, one control, one look.** A variant lives in the primitive, never in a `className`
  override. Show names, not IDs: machine IDs and paths go behind a "Copy …" item or a tooltip.
- **Simplicity never costs accessibility.** Everything hidden stays reachable by keyboard and by
  screen reader, and the contrast gates pass.

## Colour tokens (`ui/desktop/src/styles/main.css`)

Use semantic tokens. The table shows Parchment values. Roche Limit shares its neutral
surfaces. Alma Mater supplies cool surfaces, navy ink, blue actions and teal selection at
18%. Parchment and Roche Limit keep orange selection at 24%. Keep geometry and motion shared.

| Utility | Light | Dark | Use |
|---|---|---|---|
| `bg-background-canvas` | `#ffffff` | `#131312` | Main panel |
| `bg-background-default` | `#ffffff` | `#1b1b19` | Cards, popovers, dialogs |
| `bg-background-muted` | `#f4f4f2` | `#232320` | Page ground, one real step off the canvas |
| `bg-background-well` | `#f5f5f3` | `#232320` | Inline code, and code wells in the preview paper |
| `bg-background-fill` | `#f4f4f2` | `#232320` | The resting fill of cards, buttons, chips, tabs and fields (not the composer card) |
| `bg-background-fill-strong` | `#eaeae6` | `#2c2c29` | Hover and press on a fill; the resting fill on the sidebar or a muted ground |
| `tint-interactive` | ink at 5% | ink at 5% | Hover (`--overlay-hover`); press is 10%, with scale 0.98 only for accent and critical buttons |
| `border-border-subtle` | `#e4e4e0` | `#302f2c` | Structural edges and floating surfaces |
| `border-border-control` | `#86847f` | `#817f7a` | Resting edge of checkboxes and radios |
| `text-text-default` | `#2a2520` | `#f4f0e6` | Primary text |
| `text-text-muted` | `#635c54` | `#b0a892` | Secondary text, metadata |
| `text-text-subtle` | `#6e6760` | `#9c937b` | Quietest text, the InfoTip glyph at rest |
| `bg-background-accent` | `#b85a32` | `#e8895f` | The one primary button; on switches and checkboxes |
| `--accent-bar` | `#cf6d47` | `#e8895f` | The 2px active-row rail and tab underline only |

Status is a wash with its own ink: `bg-wash-danger` with `text-text-danger`, and the same for
success, warning and info. A colour a utility names needs a `--color-*` mirror in `@theme inline`.
Generate families from `ui/desktop/themes/*.theme.mjs` with `npm run themes` and verify with
`npm run check:themes`. Keep light before dark. Measure actual washes with `npm run check:contrast`.
Text and syntax need 4.5:1. Selected syntax, focus edges, essential marks and active bars need 3:1.
Keep the per-slot terminal, graph and avatar checks. Accent badges use 12% light and 16% dark,
or 16% in both modes for Alma Mater. Its critical button uses 14%. Keep reference chips,
privacy labels and permission states distinct.

## Fills, lines and shadows

Fills come before lines (design.md 9.11). Write `bg-background-fill border border-transparent`, and
`hover:bg-background-fill-strong` where it responds to the pointer: keep the 1px border transparent,
never `border-0`, so nothing moves and forced colours still draw the edge. On the sidebar or a muted
ground, rest on `bg-background-fill-strong`: put `.br-ground-recessed` on that ground and the shared
controls on it follow. A control inside a filled card rests on `bg-background-default`; `Card`, `Note`
and dialog panels do it for their children, and a filled box of your own adds `.br-fill-surface`.
Inside a dark popover the fill is a well under the lifted ground, its hover
step and the off switch track go deeper; the tokens re-point themselves, so write nothing special. Lines stay only on structural
edges (the band edge, pane dividers, resize handles, rules inside a filled table) and on floating
surfaces, which keep a hairline and a shadow.
Row lists drop the hairline between rows when spacing and the hover fill separate them
(`.br-rows-flat` on the list's shell). Hairlines are
straight: no `border-bottom` on a rounded row. Crew keeps its own recipes.

**The composer card is not a fill** (owner message 17, R-32; a chat and Home, and the in-place message
edit card). It is the page ground, `bg-background-default border border-border-subtle/60`, with no
`.br-fill-surface`, so a control in it rests as on any page ground. Its accent focus edge and working
sweep turn that same 1px border. Its classes are `components/composer/composerCard.ts`. A white card with a
resting hairline there is correct. In Alma Mater use the control border and add a 1px inset
accent when the textarea has focus and the composer is idle. Preserve the working sweep.

| Token | Use |
|---|---|
| **No shadow** | Cards, rows, page sections, bands, panels, tab strips |
| `--shadow-composer` | The chat composer |
| `--shadow-popover` | Menus, popovers and toasts |
| `--shadow-modal` | Dialogs and sheets |
| **Inset hairline** | The flat selected segment, with default ink in Alma Mater |

## Type

Use the [type roles](../../docs/desktop-ui/v16-design.md#choosing-a-text-role) at scale 1. Field uses
Schibsted Grotesk for UI and reading, Source Serif 4 at 600 for editorial headings and JetBrains
Mono for code. Alma Mater uses the Helvetica Neue stack, with EB Garamond for greetings only.
Keep [licensed fonts](../../docs/desktop-ui/v16-design.md#shipping-fonts-offline) local with their
package and upstream SIL OFL notices. Preserve CSP and sandbox isolation.

| Role | Size / line, weight | Use |
|---|---|---|
| `text-supporting` | 12/16, 400 | Metadata, times, helper and tooltip text, table heads |
| `text-chip` | 12/16, 500 | Badges and chips, sentence case |
| `text-secondary` | 14/20, 400 | Sidebar and menu rows, tab labels, table cells, composer controls |
| `text-code` | 12/20, 400 | Code and terminal |
| `text-body` / `text-label` | 14/20, 400 / 500 | UI prose and values / control text and row titles |
| `text-prose` | 15/24, 400 | Chat markdown, documents, Crew messages |
| `text-band` and `text-section` | 17/24, 600 | Alma Mater uses 17/24 and 16/22 at 500 |
| `text-card` and `text-subheading` | 16/22 and 19/26, 600 | Alma Mater uses 15/22 and 18/24 at 500 |
| `text-greeting` | 30/38, 400 | Home and empty chat only. Alma Mater uses 34/40 at 500. |

Keep `text-title` for statistics. Use heading roles for markdown and preserve the front matter hierarchy. Chat code blocks and
tables use `.br-md-code` and `.br-md-table`. Keep tracking, weights and sizing in roles. Scale
once with Text size. Use tabular lining digits and natural punctuation widths for measured values.
Keep mixed names proportional. When fonts load, remeasure terminals and redraw canvas labels.

## Spacing, rows and radii

| What | Value |
|---|---|
| Spacing | 2, 4, 6, 8, 12, 16, 20, 24, 32; 8 is the default gap and 16 the default inset |
| Bands (`h-chrome`) | 44px; the three shell bands move together |
| Dock strips (`h-dock`), tabs (`h-tab`) | 36px, 32px |
| Rows | `h-row-nav` 28 (app sidebar, 14px), `h-row-rail` 32 (menus, Crew), `min-h-row` 40 |
| Buttons | Compact, xs and sm 28px, default and lg 32px. Icon buttons are square with zero padding. |
| Icons | 16px by default and 20px in a 40px empty tile. Use 1.25px non-scaling strokes on line geometry. |
| Corners | Square ends on active bars and tracks, 2px nested marks, 4px controls, 6px blocks and floats, 10px surfaces and frames |

Use [shape roles](../../design.md#34--radius). The legacy `--radius-inner` resolves to 4px.
Use `--shape-inner` for 2px. Reserve full rounding for circular data marks, rings, spinners
and system lights. Preserve brand artwork, masks, object shapes and the private lock badge.

## Controls: one job, one control

Use the primitive in `components/ui/`, never a raw `<button>` or `<input>` with its own classes.

- `Switch` when the change applies now, on the right, named by the row's visible label (no
  "Toggle …", no "Enable …"). Use a 36×20px track in a 36×28px target. The flat 14px thumb
  moves from x=3 in muted ink to x=19 in on-accent ink. Alma Mater adds an inset control edge
  when off and unfocused. Put `Checkbox` on the left for choices or form options. Its 16px box
  has 2px corners, a 1px control border and a 28px target. Preserve the mixed state.
- `SegmentedControl` for two to four short options. Use a neutral 28px track with 2px padding,
  24px segments and a flat selected thumb with an inset hairline. `Select` for four or more,
  or options that need a line each. `CustomRadio` only in dialogs and forms. Underline `Tabs`.
- Menus: 32px rows at 14px, a trailing check on the selected item, sentence-case group labels.
- `Button`: `default` is the one accent button per view, `secondary` the usual second action,
  `ghost` for icon actions, `destructive` a danger wash. A disabled `default` or `destructive` draws
  the disabled `secondary` (colour means "this will do something"); a primary that must stay
  clickable to say what is missing is `secondary` until it can act. Fields are 32px, filled, with
  no resting edge; the focus treatment draws it.
- `InfoTip` for help: a visible 16px glyph in a 28px target, plain text, at most two sentences, never inside a
  `<label>`. Help text never goes in `title=`.
- `SettingRow` and `SettingSection` for labeled settings with a trailing control. Settings
  has a single page with Advanced disclosure. Keep the full privacy disclosure outside
  Advanced and honor section links into collapsed content.
- `RowActions`: shown on hover, `:focus-within`, an open menu and always under `(hover: none)`;
  right-click opens the same menu. Only opacity changes.
- `FilterInput` (28px, "Filter", ⌘F), `PageHeader` for a view's band, `ModalShell` for dialogs:
  pinned to the top so it grows downward, with a hairline under the header, unless a call site says
  `anchor="center"` and why.

Focus follows D-15: a control shifts its fill (`.biorouter-focus-surface`), a row takes
`--background-focus` and an inset 2px `--border-focus` edge, a tab firms its underline. Never write
`outline-none`, `focus:ring-*` or `focus-visible:ring-*` at a call site.

## Family accent

Reserve the family accent for the active-row rail, the focused field and composer edge, the one
primary button, a ready Send button, switches and checkboxes when on, the active tab underline, the
in-progress to-do glyph, the working sweep, links, selection, the heatmap ramp, "New" or unread
marks and the private-chat lock badge. Hover is always neutral. Never a coloured divider, section
header or card background.

## Motion

Layout snaps and content glides. Animate only `transform`, `opacity` and `clip-path`, with tokens:
`--dur-fast-min` 95ms, `--dur-fast` 125, `--dur-fast-max` 175, `--dur-med-min` 250, `--dur-med` 300,
`--dur-slow` 525 (ambient loops only); `--ease-out` for everything, `--ease-spring` for physical
gestures only. In TypeScript use `styles/motion.ts`; shared classes are `.br-enter`, `.br-crossfade`
and `.br-highlight`. Exits are one tier faster than entrances. Nothing animates during a resize, on a
first placement or after navigation, and a row never moves under the pointer. Reduced motion is
honoured in CSS, JS and the main process.

## Copy

Sentence case. The noun is "chat"; the names are "Biorouter" and "BAAM". American spelling and the
typographic ellipsis. No em or en dashes as punctuation, no marketing words. A one-line menu label
takes no trailing period. InfoTip text is at most two full sentences, about 160 characters.

## Checklist

- [ ] Tokens only: no hex, no `rgba()`, no Tailwind grey such as `gray-*` or `slate-*`.
- [ ] Type roles only, and `npx vitest run src/styles/typeScale.test.ts` passes.
- [ ] No shadow on a card, row or section, and no box inside a box.
- [ ] Use the family accent only in the listed states. Keep hover neutral.
- [ ] Each job uses its one primitive from `components/ui/`, with no visual override.
- [ ] Explanations sit in an `InfoTip`; errors, refusals and privacy text stay visible.
- [ ] Hidden actions are reachable by keyboard and screen reader.
- [ ] Checked in light and dark, in all three families; `npm run lint:check` passes.
- [ ] A rule something depends on is authored CSS, not a new Tailwind class.

## Where things live

| What | Where |
|---|---|
| Tokens and shared classes | `ui/desktop/src/styles/main.css` |
| Primitives | `ui/desktop/src/components/ui/` |
| Icons | `components/icons/app-icons.tsx`; one glyph per concept in `entity-icons.ts` |
| The reference | `ui/desktop/src/components/crew/` |
| The full record | [Design system](../../design.md) and [v16 design](../../docs/desktop-ui/v16-design.md) |
