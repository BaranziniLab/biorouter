import React from 'react';
import { Outlet, useNavigate, useLocation } from 'react-router-dom';
import AppSidebar from '../BioRouterSidebar/AppSidebar';
import { View, ViewOptions } from '../../utils/navigationUtils';
import { useNavigation } from '../../hooks/useNavigation';
import { SidebarInset, SidebarProvider, useSidebar } from '../ui/sidebar';
import { CrewColumnProvider } from '../crew/CrewColumnSlot';
import { isBrowserSurface } from '../../utils/surface';
import './shell.css';
import DependencySetupModal from '../DependencySetupModal';
import ExtensionUpdateReporter from '../ExtensionUpdateReporter';
import {
  getTitlebarControlReserve,
  TitlebarControls,
  TITLEBAR_CONTROL_RESERVE_PROPERTY,
} from './TitlebarControls';
import { SIDEBAR_COMPACT_WIDTH } from './yieldLadder';
import { MOTION } from '../../styles/motion';

const SIDEBAR_AUTO_COLLAPSE_WIDTH = SIDEBAR_COMPACT_WIDTH;

/**
 * The `<body>` class `main.css` keys the "layout snaps while the window moves" rule on. Spelled
 * out here, not read from `RESIZING_CLASSES`: `styles/motion.test.ts` pins this file to the name.
 */
const WINDOW_RESIZING_CLASS = 'biorouter-window-resizing';

/**
 * What the width watcher should do to the sidebar, given a width sample.
 *
 * Pure and exported so the rule can be tested without geometry: the bug this
 * encodes was a STATE bug (the effect fighting the user's own click), not a
 * layout one, so it is provable in a unit test.
 *
 * `wasCompact` is the side of the threshold we were on last sample, or null if
 * we have never sampled. Anything other than a CROSSING returns 'none' — that
 * is the whole point: if the width did not change buckets, the sidebar is in
 * the state the user asked for and we must not touch it.
 */
export type SidebarAutoCollapseAction = 'collapse' | 'restore' | 'none';

export function sidebarAutoCollapseAction(opts: {
  wasCompact: boolean | null;
  isCompact: boolean;
  open: boolean;
  autoCollapsed: boolean;
}): SidebarAutoCollapseAction {
  const { wasCompact, isCompact, open, autoCollapsed } = opts;
  // Not a crossing → the user's state stands.
  if (wasCompact === isCompact) return 'none';
  // Crossed INTO compact: only take the sidebar away if it is actually showing.
  if (isCompact) return open ? 'collapse' : 'none';
  // Crossed OUT of compact: only give it back if WE were the ones who took it.
  return autoCollapsed ? 'restore' : 'none';
}

/**
 * The routes rendered OUTSIDE the app shell (`App.tsx` declares them beside, not inside, the
 * `AppLayout` route). They keep the 32px titlebar drag strip as their only drag region.
 * `/apps` and `/standalone-app` are retired addresses that redirect home.
 */
const ROUTES_OUTSIDE_THE_SHELL = [
  '/launcher',
  '/welcome',
  '/configure-providers',
  '/apps',
  '/standalone-app',
] as const;

/**
 * Whether a route owns its top band: true for every route INSIDE the app shell.
 *
 * Every surface in the shell now opens with a 44px band of its own: the chat header (`/`,
 * `/pair`), Crew's bands (`/crew`), and `PageHeader` everywhere else (`/settings`,
 * `/extensions`, `/applications`, `/sessions`, `/schedules`, `/workflows`, `/skills`,
 * `/knowledge`, `/shared-session`, `/permission`, and the `*` catch-all, whose
 * `NotFoundView` renders `PageHeader`). Home (`/`) has no band, only its greeting, and still
 * belongs here: nothing of its own sits under the strip either.
 *
 * On these routes the 32px titlebar drag strip stops taking pointer events (`main.css`,
 * `body.biorouter-chat-route-active .titlebar-drag-region`), so it cannot take the clicks
 * meant for the band's controls (issue #74), and the band's own drag rect (`PageHeader`'s
 * `.biorouter-page-header-bar`, the chat header's title rect) is what drags the window.
 *
 * ⚠ Written as "inside the shell" rather than as a list of band routes on purpose: a new route
 * added to the shell is covered the day it lands, so it cannot reintroduce issue #74 by being
 * forgotten here. jsdom sees no drag rects, so the only proof that a band's controls take a
 * click and its empty space drags the window is the real app, with the sidebar open and
 * collapsed.
 */
export function routeOwnsTopBand(pathname: string): boolean {
  return !ROUTES_OUTSIDE_THE_SHELL.some(
    (route) => pathname === route || pathname.startsWith(`${route}/`)
  );
}

/**
 * The body class the `main.css` rule keys on. The name predates the bands (it was set only on
 * the chat and Crew routes); it is kept so the stylesheet rule, owned by the sidebar workstream,
 * does not have to move with this predicate.
 */
export const TOP_BAND_ROUTE_BODY_CLASS = 'biorouter-chat-route-active';

/** Keeps the top-band body class on `<body>` exactly while a band route is showing. */
export function useTopBandRouteBodyClass(pathname: string): void {
  React.useEffect(() => {
    document.body.classList.toggle(TOP_BAND_ROUTE_BODY_CLASS, routeOwnsTopBand(pathname));
    return () => document.body.classList.remove(TOP_BAND_ROUTE_BODY_CLASS);
  }, [pathname]);
}

const AppLayoutContent: React.FC = () => {
  const navigate = useNavigate();
  const location = useLocation();
  const safeIsMacOS = !isBrowserSurface() && (window.electron?.platform || 'darwin') === 'darwin';
  const { showRail, isMobile, open, openMobile, setOpen } = useSidebar();
  const autoCollapsedSidebarRef = React.useRef(false);
  const resizeSettlingTimerRef = React.useRef<number | null>(null);
  // `open` is read by the width watcher but must NOT be one of its deps — see
  // the comment on that effect. A ref keeps the watcher's view of `open` fresh
  // without re-running it every time the user toggles the sidebar.
  const sidebarOpenRef = React.useRef(open);
  sidebarOpenRef.current = open;
  // Which side of SIDEBAR_AUTO_COLLAPSE_WIDTH we were on last time the watcher
  // ran. `null` = never measured, so the first run counts as a crossing.
  const wasCompactRef = React.useRef<boolean | null>(null);

  // Hide buttons when mobile sheet is showing
  const shouldHideButtons = isMobile && openMobile;

  useTopBandRouteBodyClass(location.pathname);

  /**
   * Put `<body>` in the "window is resizing" state NOW and keep it there until the window has
   * been still for `MOTION.resizeSettleMs` (`main.css` zeroes the sidebar's gap, panel and inset
   * transitions under it, and `isWindowResizing()` stills the JS glides).
   *
   * Stable, and shared by the `resize` listener below and by the width watcher. The watcher must
   * not wait for the listener: see the comment on that effect.
   */
  const holdWindowStill = React.useCallback(() => {
    document.body.classList.add(WINDOW_RESIZING_CLASS);
    if (resizeSettlingTimerRef.current !== null) {
      window.clearTimeout(resizeSettlingTimerRef.current);
    }
    resizeSettlingTimerRef.current = window.setTimeout(() => {
      resizeSettlingTimerRef.current = null;
      document.body.classList.remove(WINDOW_RESIZING_CLASS);
    }, MOTION.resizeSettleMs);
  }, []);

  /**
   * Auto-collapse the sidebar when the window gets too narrow, and restore it
   * when there is room again.
   *
   * This reacts ONLY to a WIDTH CROSSING — never to `open` itself. The previous
   * version listed `open` in its deps, which turned it into a reconciliation
   * that re-ran on every toggle, and that made the un-collapse button dead:
   *
   *   1. wide window, user collapses the sidebar by hand  → open=false, and the
   *      auto-collapse branch never ran, so autoCollapsedSidebarRef stayed FALSE
   *   2. user shrinks the window under the threshold → `shouldCollapse && open`
   *      is false (it is already closed), so the ref STILL stays false
   *   3. user clicks the toggle to bring it back → open=true re-runs this effect
   *      → `shouldCollapse && open && !ref` is now true → setOpen(false)
   *
   * The sidebar snapped shut inside the same tick as the click, so the button
   * looked broken and the rail was unrecoverable until you clicked a second
   * time. Gating on a crossing means a user toggle can never re-arm this.
   *
   * ⚠ A LAYOUT effect, so a window that opens below rung 1 is an overlay from
   * the first frame anything measures. The sidebar starts open, and as a passive
   * effect this ran after every child's passive effect had already measured the
   * page beside a docked 288px column: the split watcher in `ChatGroupsShell`
   * read a 721px window as a 433px box, merged a two-pane split that fits, and
   * then dropped the snapshot it owed back as the person's own (measured on a
   * reload at the window's floor, 2026-11-19). Below the old 1048px floor only a
   * split of three or more could be caught that way; the 721px floor made it
   * every two-pane split under a 1009px window. Its cleanup therefore leaves the
   * overlay class alone: it re-runs on every toggle (`setOpen` changes), and a
   * cleanup that lifted the class did so in the middle of that commit, under the
   * panel's own layout effect that moves focus into an overlay ⌘B opens. The
   * class goes when the layout does (the effect after this one).
   */
  React.useLayoutEffect(() => {
    const updateSidebarMode = () => {
      const shouldCollapse = window.innerWidth < SIDEBAR_AUTO_COLLAPSE_WIDTH;
      const action = sidebarAutoCollapseAction({
        wasCompact: wasCompactRef.current,
        isCompact: shouldCollapse,
        open: sidebarOpenRef.current,
        autoCollapsed: autoCollapsedSidebarRef.current,
      });
      const crossed = wasCompactRef.current !== null && wasCompactRef.current !== shouldCollapse;
      wasCompactRef.current = shouldCollapse;

      // Hold the window still while the sidebar changes sides of the rung, BEFORE anything below
      // touches it (vision V1-R4-1). The marking listener cannot be counted on to have run first.
      // Chromium fires window `resize` listeners in registration order whatever their capture
      // flag, and after a load this one is registered ahead of both markers (the provider's and
      // the one below). Only a re-run of this effect, which every change of `open` causes, moves
      // it to the end, so only the first crossing after a load slid. React commits `setOpen` for
      // a discrete event in the microtask right after this listener returns, and a chat reads
      // layout in that commit, so styles resolved with the sidebar collapsed and `<body>`
      // unmarked, and the gap's width and the panel's translate eased against the resize. The
      // class left by the PREVIOUS event cannot be counted on either: it lapses
      // `MOTION.resizeSettleMs` after it, and a window set to sizes by a script, or a maximise,
      // lands the crossing on a later step. A person's own toggle is no crossing and holds
      // nothing, so it still slides.
      if (crossed || action !== 'none') holdWindowStill(); // @hold-before-move
      document.body.classList.toggle('biorouter-sidebar-compact', shouldCollapse && !isMobile);

      if (action === 'collapse') {
        // Remember that WE took the sidebar away, so we know to give it back.
        autoCollapsedSidebarRef.current = true;
        setOpen(false);
      } else if (
        crossed &&
        !shouldCollapse &&
        !autoCollapsedSidebarRef.current &&
        sidebarOpenRef.current
      ) {
        // A temporary overlay must not reopen a dock the person closed by hand.
        setOpen(false);
      } else if (action === 'restore') {
        autoCollapsedSidebarRef.current = false;
        setOpen(true);
      }
    };

    updateSidebarMode();
    window.addEventListener('resize', updateSidebarMode);
    return () => window.removeEventListener('resize', updateSidebarMode);
  }, [isMobile, setOpen, holdWindowStill]);

  React.useEffect(() => () => document.body.classList.remove('biorouter-sidebar-compact'), []);

  // Marks every resize, crossing or not. Its own effect, apart from the watcher, on purpose: the
  // watcher re-runs whenever `setOpen` changes identity (every toggle), and a cleanup that lifted
  // the class there would drop the hold a crossing has just taken, before the styles that need
  // it are resolved. `holdWindowStill` never changes, so this one runs once.
  React.useEffect(() => {
    window.addEventListener('resize', holdWindowStill);
    return () => {
      window.removeEventListener('resize', holdWindowStill);
      if (resizeSettlingTimerRef.current !== null) {
        window.clearTimeout(resizeSettlingTimerRef.current);
        resizeSettlingTimerRef.current = null;
      }
      document.body.classList.remove(WINDOW_RESIZING_CLASS);
    };
  }, [holdWindowStill]);

  // Keep every top-level route on the shared navigation mapping.
  const navigateToView = useNavigation();
  const setView = (view: View, viewOptions?: ViewOptions) => navigateToView(view, viewOptions);

  const handleSelectSession = async (sessionId: string) => {
    // Navigate to chat with session data
    navigate('/', { state: { sessionId } });
  };

  return (
    <div
      className="biorouter-shell relative flex w-full min-w-0 flex-1"
      data-rail={showRail ? 'visible' : 'hidden'}
      style={
        {
          [TITLEBAR_CONTROL_RESERVE_PROPERTY]: `${showRail ? 0 : getTitlebarControlReserve(safeIsMacOS)}px`,
        } as React.CSSProperties
      }
    >
      <TitlebarControls hidden={shouldHideButtons} isMacOS={safeIsMacOS} />
      <AppSidebar
        onSelectSession={handleSelectSession}
        setView={setView}
        currentPath={location.pathname}
      />
      <SidebarInset
        onPointerDownCapture={(event) => {
          // A portalled popover bubbles through React but lives outside the page.
          if (
            open &&
            document.body.classList.contains('biorouter-sidebar-compact') &&
            event.currentTarget.contains(event.target as Node)
          )
            setOpen(false);
        }}
      >
        <main
          className="route-container biorouter-route-surface relative z-[60] flex h-full min-h-0 min-w-0 flex-1 flex-col"
          data-route-path={location.pathname}
        >
          <Outlet />
        </main>
      </SidebarInset>
      {open && !isMobile && <div className="shell-overlay-exclusion" aria-hidden="true" />}
    </div>
  );
};

export const AppLayout: React.FC = () => {
  return (
    <SidebarProvider>
      <CrewColumnProvider>
        <AppLayoutContent />
      </CrewColumnProvider>
      <DependencySetupModal />
      <ExtensionUpdateReporter />
    </SidebarProvider>
  );
};
