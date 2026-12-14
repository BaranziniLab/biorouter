# Narrow and short windows

> **What this is.** What gives way, and in what order, as the desktop window gets narrower or shorter: the sidebar, Home's composer and usage card, and the page bands, down to the window's minimum size.
> **Status:** Current for v16, December 2026
> **Audience:** anyone changing Home, the window's minimum size, the yield ladder, a page band, or the sidebar's narrow layout.

The [v16 shell](v16-design.md) has a navigation rail and a separate conversation column. The window can get much narrower than both of them plus a full-width chat.

## The order things give way

1. The [Chat summary](chat-summary-rail.md) needs 1366px in its own pane after a side preview. In less room its button opens a popover.
2. At window widths of 1170px or more, the conversation column can dock. Reserve 94px for the rail and gutters and 816px for the chat. At 1170px the column can use up to 260px. At 1270px it can use its full 360px maximum. A temporary cap preserves the user's preferred width.
3. Below 1170px the column overlays the page. Below 815px the rail also yields and the sidebar carries the navigation labels. The browser has a separate drawer rule below 930px.
4. Home's composer narrows with its actual column. The usage heat map needs the full 760px measure. When the column is narrower, Home keeps the greeting and composer and hides the card.

The desktop window stops at **721px** (`WINDOW_MIN_WIDTH` in `Layout/yieldLadder.ts`). A two-pane split needs two 360px panes and a 1px splitter. Keep that floor independent of the preferred sidebar width.

## Short windows

The window's minimum height stays 600px. Home's column (the greeting and the usage card) is centred in the room above the composer, and the card yields before it can touch the composer:

- **Whole card** while the greeting, the card and a 24px gap above the composer all fit.
- **Tiles only** where they do not: the heat map and its footnote fold away. This is what the shortest window shows with the Larger text size, or with a greeting that wraps to two lines.
- **No card** where even the tiles would not leave the gap.

Below that, the existing container queries on `.biorouter-home-content` compact the greeting and then hide it (under a 340px room, which only a `biorouter serve` browser reaches), and Home scrolls as a last resort.

The decision is `homeUsageFit` in `ui/desktop/src/components/sessions/homeUsageFit.ts`, a pure function of measured boxes, kept by `useHomeUsageFit`. A folded card or heat map is clipped to zero height, never unmounted, so the card keeps its natural size and is measured in every state; the answer cannot change its own inputs, so there is no loop and no return buffer. A hidden card is also `inert`. The gap is the column's own 24px bottom padding.

## The sidebar below 930px

`useIsMobile` turns true under 930px, and in a browser (`biorouter serve`) the sidebar becomes a drawer there. The desktop window used to stop above that width; now it does not, and it keeps the overlay sidebar it has below rung 1 at every width it allows (`ui/desktop/src/components/ui/sidebar.tsx`). One way to fold, the titlebar controls in place, and the titlebar reserve every page band keys on (`[data-slot='sidebar'][data-state='collapsed']`) still in force. In the drawer that selector did not match, so page titles slid under the macOS traffic lights.

The browser's drawer is portalled over the page. `SidebarProvider` marks the wrapper with `data-sidebar-drawer` so each band can reserve space for the floating controls. Check the search field, Add menu and page actions on Skills, Extensions and Workflows with the drawer closed and open.

The sidebar starts open, so a window that opens below rung 1 collapses it on the first frame. `AppLayout`'s width watcher does that in a layout effect, before anything on the page measures itself. As a passive effect it ran after the chat groups' split watcher had already measured the page beside a docked column, and a reload at the floor merged a two-pane split that fits and then lost it. Its cleanup leaves the overlay class (`biorouter-sidebar-compact`) alone, because it re-runs on every toggle, and lifting the class mid-commit stopped ⌘B moving focus into the overlay; the class goes when the layout unmounts.

## Page bands at the floor

At the floor, check the titlebar reserve on every page. On Knowledge, the Sources/Graph controls share the band with the title in a narrow pane. Counts yield while those controls and the reserve compete for room. On Crew, check a connected workspace as well as the welcome screen. The details pane must leave the channel reachable when there is too little space to dock.

## Where it is pinned

| Test | Holds |
|---|---|
| `styles/measures.test.ts` | `minWidth` equals `WINDOW_MIN_WIDTH`, a two-pane split fits at it, rung 1 folds the sidebar before the composer narrows, Home's narrowest composer is wider than a pane's, and the docked column budget. |
| `sessions/homeUsageFit.test.ts` | Every branch of the decision, unmeasured input, and the CSS it draws with (the clip, the 24px gap, the measured box). |
| `sessions/homeLayout.browser.test.tsx` | Home in Chromium at widths from the floor to 1048 and heights 600 to 900: the composer is fluid to the floor and centred, the card shows only at its measure, nothing above the composer touches it or is cut off, the Larger text case drops the heat map, and the pane composer at the chat floor is usable. |
| `Layout/windowFloor.browser.test.tsx` | The Knowledge band at the floor with its widest labels and the titlebar reserve: the counts fold and nothing overlaps or overflows; they stay from the 860px step and beside a docked sidebar. |
| `ui/sidebar.test.tsx` | A narrow desktop window keeps the overlay; the drawer belongs to the browser, and only the drawer marks the wrapper `data-sidebar-drawer`. |
| `Layout/drawerBand.browser.test.tsx` | In a browser drawer from 360px to 929px, the Skills, Extensions and Workflows bands start after the titlebar reserve, nothing overlaps or runs past the bar, the filter keeps its floor, and with room nothing changes size. |
| `Layout/AppLayout.test.tsx` | Below rung 1 the overlay class is on `<body>` before the page's first effects run. |

## Related documentation

- [When the app "stops scaling with the window"](window-scaling-regressions.md): why the window's minimum size is a floor, not a cap, and what it used to protect.
- [Compact panes](compact-panes.md): rung 5, what a pane in a split shows under the chat floor.
- [The chat composer](chat-composer.md): the one-line composer Home and every chat share.
- [The preview panel in a narrow pane](preview-panel/narrow-panes.md): rung 2, which a window near the floor reaches with a single pane.
