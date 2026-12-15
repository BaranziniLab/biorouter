import {
  type PointerEvent,
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useRef,
  useState,
} from 'react';
import { prefersReducedMotion } from '../../../styles/motion';
import { TAB_CLOSE_CLASS } from '../../chatGroups/tabClasses';
import { Check, ChevronDown, X } from '../../icons/app-icons';
import {
  tabEdgeFadeOf,
  tabRevealScrollLeft,
  useTabStripOverflow,
  useTabStripScrolledEdges,
} from '../../Layout/useTabStripOverflow';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
  MENU_ROW_TRAILING_CLASS_NAME,
} from '../../ui/dropdown-menu';
import { artifactHoverTitle, iconForArtifact } from '../artifactIdentity';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';

/** A tab as the strip draws it: what its entry shows now, if anything yet. */
export type StripTab = {
  id: string;
  /** Null for an empty tab, and for a figure not loaded yet after a reload. */
  artifact: ArtifactSource | null;
};

/** The strip's tabs and the one in front. */
export type StripState = {
  tabs: StripTab[];
  activeTabId: string | null;
};

// The strip's hooks are called by the panel, beside its other hooks, and not by `PanelTabStrip`:
// a child's effects run before its parent's, and these have their place among the panel's own.

/** The tab list, whether it hides a tab, and which of its ends are scrolled past. */
export function useTabStripMeasures(tabCount: number) {
  const tabListRef = useRef<HTMLDivElement | null>(null);
  /**
   * Rung 3 (D-32) for the panel's strip, through the SAME rule the chat strip
   * uses — card Z's "one tab, three surfaces" is only true if the rule is shared
   * too. Called with the panel's other hooks: the panel early-returns after them
   * when there is no active artifact.
   */
  const showTabOverflowMenu = useTabStripOverflow(tabListRef, tabCount);
  // Which ends of the tab list are scrolled past, for the edge fade. The chat strip
  // reads the same hook, so the two fades are one rule. The tablist mounts once a
  // tab is open, after this hook; the hook follows the element the ref holds.
  const tabListScrolled = useTabStripScrolledEdges(tabListRef);
  return { tabListRef, showTabOverflowMenu, tabListScrolled };
}

/** Keeps the front tab in view, and reorders tabs by dragging one onto another. */
export function useTabStripPointer({
  tabState,
  onReorder,
  tabListRef,
  showTabOverflowMenu,
  activateTab,
}: {
  tabState: StripState;
  /** The dragged tab takes the target's place. */
  onReorder: (draggedTabId: string, targetTabId: string) => void;
  tabListRef: RefObject<HTMLDivElement | null>;
  showTabOverflowMenu: boolean;
  activateTab: (tab: StripTab) => void;
}) {
  const onReorderRef = useRef(onReorder);
  onReorderRef.current = onReorder;
  const [draggedTabId, setDraggedTabId] = useState<string | null>(null);
  const [dragOverTabId, setDragOverTabId] = useState<string | null>(null);
  const draggedTabIdRef = useRef<string | null>(null);
  const tabPointerGestureRef = useRef<{
    tabId: string;
    startX: number;
    startY: number;
  } | null>(null);
  const dragOverTabIdRef = useRef<string | null>(null);
  const suppressTabClickRef = useRef(false);
  const suppressTabClickTimerRef = useRef<number | null>(null);
  const activeTabButtonRef = useRef<HTMLButtonElement | null>(null);
  const hasTabs = tabState.tabs.length > 0;

  /**
   * Keep the active tab whole inside the tab list (P0 1).
   *
   * It runs when the active tab or the tab count changes, when the ▾ overflow
   * button mounts (it narrows the list one render AFTER the overflow is
   * measured, which is how the active tab used to end up clipped behind it), and
   * whenever the list itself is resized. It scrolls the LIST, never
   * `scrollIntoView`, so no ancestor (the split box, the chat column) can be
   * scrolled along with it. Instant on a resize; smooth on a switch unless the
   * person asked for less motion.
   *
   * "Whole" means clear of the edge fade (`--tab-edge-fade`, 32px), not just inside
   * the box: an end with tabs scrolled past it fades, and a tab revealed only to 8px
   * from that end had its close slot and the end of its accent strip under the fade
   * (V2-R4-4, the chat strip's defect; the panel had the same 8px reveal).
   * `tabRevealScrollLeft` is the one rule for both strips; it returns null for a
   * tab that is already shown, so the ResizeObserver can call this freely.
   */
  const revealActiveTab = useCallback(
    (behavior: 'auto' | 'smooth') => {
      const list = tabListRef.current;
      const tab = activeTabButtonRef.current?.closest<HTMLElement>('.br-tab');
      if (!list || !tab) return;
      const listRect = list.getBoundingClientRect();
      const tabRect = tab.getBoundingClientRect();
      // Unlaid-out (a hidden group, jsdom): nothing to reveal against.
      if (listRect.width === 0 || tabRect.width === 0) return;
      // Prefer layout width while a new tab is animating into place.
      const tabWidth = tab.offsetWidth || tabRect.width;
      const tabCentre = tabRect.left + tabRect.width / 2;
      const left = tabRevealScrollLeft({
        tabLeft: tabCentre - tabWidth / 2 - listRect.left - list.clientLeft + list.scrollLeft,
        tabWidth,
        scrollLeft: list.scrollLeft,
        clientWidth: list.clientWidth,
        scrollWidth: list.scrollWidth,
        fade: tabEdgeFadeOf(list),
      });
      if (left === null) return;
      if (typeof list.scrollTo === 'function') list.scrollTo({ left, behavior });
      else list.scrollLeft = left;
    },
    [tabListRef]
  );

  useEffect(() => {
    revealActiveTab(prefersReducedMotion() ? 'auto' : 'smooth');
  }, [revealActiveTab, showTabOverflowMenu, tabState.activeTabId, tabState.tabs.length]);

  // Keep the active tab whole when the list is resized. The edge flags are the
  // hook's (`useTabStripScrolledEdges`); only the reveal is the panel's own.
  useEffect(() => {
    const list = tabListRef.current;
    if (!list || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => revealActiveTab('auto'));
    observer.observe(list);
    return () => observer.disconnect();
    // Re-attached when the list mounts (the panel early-returns with no tab).
  }, [revealActiveTab, hasTabs, tabListRef]);

  useEffect(() => {
    const moveTabPointer = (event: globalThis.PointerEvent) => {
      const gesture = tabPointerGestureRef.current;
      if (!gesture) return;

      if (!draggedTabIdRef.current) {
        const distance = Math.hypot(event.clientX - gesture.startX, event.clientY - gesture.startY);
        if (distance < 5) return;
        draggedTabIdRef.current = gesture.tabId;
        suppressTabClickRef.current = true;
        setDraggedTabId(gesture.tabId);
      }

      event.preventDefault();
      const target = document
        .elementFromPoint(event.clientX, event.clientY)
        ?.closest<HTMLElement>('[data-artifact-tab-id]');
      const targetTabId = target?.dataset.artifactTabId ?? null;
      const nextDragOverTabId = targetTabId === gesture.tabId ? null : targetTabId;
      dragOverTabIdRef.current = nextDragOverTabId;
      setDragOverTabId(nextDragOverTabId);
    };

    const finishTabPointer = () => {
      const sourceTabId = draggedTabIdRef.current;
      const targetTabId = dragOverTabIdRef.current;
      if (sourceTabId && targetTabId) {
        onReorderRef.current(sourceTabId, targetTabId);
      }
      window.clearTimeout(suppressTabClickTimerRef.current ?? undefined);
      suppressTabClickTimerRef.current = window.setTimeout(() => {
        suppressTabClickRef.current = false;
        suppressTabClickTimerRef.current = null;
      }, 0);
      tabPointerGestureRef.current = null;
      draggedTabIdRef.current = null;
      dragOverTabIdRef.current = null;
      setDraggedTabId(null);
      setDragOverTabId(null);
    };

    window.addEventListener('pointermove', moveTabPointer);
    window.addEventListener('pointerup', finishTabPointer);
    window.addEventListener('pointercancel', finishTabPointer);
    return () => {
      window.removeEventListener('pointermove', moveTabPointer);
      window.removeEventListener('pointerup', finishTabPointer);
      window.removeEventListener('pointercancel', finishTabPointer);
      window.clearTimeout(suppressTabClickTimerRef.current ?? undefined);
    };
  }, []);

  const beginTabPointerDrag = (event: PointerEvent<HTMLButtonElement>, tabId: string) => {
    if (event.button !== 0) return;
    tabPointerGestureRef.current = {
      tabId,
      startX: event.clientX,
      startY: event.clientY,
    };
  };

  const activateTabFromPointer = (tab: StripTab) => {
    if (suppressTabClickRef.current) {
      suppressTabClickRef.current = false;
      window.clearTimeout(suppressTabClickTimerRef.current ?? undefined);
      suppressTabClickTimerRef.current = null;
      return;
    }
    activateTab(tab);
  };

  return {
    activeTabButtonRef,
    draggedTabId,
    dragOverTabId,
    beginTabPointerDrag,
    activateTabFromPointer,
  };
}

export function PanelTabStrip({
  tabState,
  tabLabel,
  loadedKindOf,
  measures: { tabListRef, showTabOverflowMenu, tabListScrolled },
  pointer: {
    activeTabButtonRef,
    draggedTabId,
    dragOverTabId,
    beginTabPointerDrag,
    activateTabFromPointer,
  },
  activateTab,
  closeTab,
  previewContentId,
  folded,
  onUnfold,
  onOverflowOpenChange,
  actions,
}: {
  tabState: StripState;
  tabLabel: (tab: StripTab) => string;
  loadedKindOf: (tab: StripTab) => ArtifactFilePreview['kind'] | undefined;
  measures: ReturnType<typeof useTabStripMeasures>;
  pointer: ReturnType<typeof useTabStripPointer>;
  activateTab: (tab: StripTab) => void;
  closeTab: (tabId: string) => void;
  /** The element the tabs control. */
  previewContentId: string;
  folded: boolean;
  onUnfold?: () => void;
  onOverflowOpenChange: (open: boolean) => void;
  /** The controls at the strip's right end. */
  actions: ReactNode;
}) {
  return (
    <div
      className="br-tabstrip no-drag relative z-50 h-chrome flex-shrink-0"
      // A folded sheet is only its strip, so the strip's bare ground is the
      // biggest target there is for "show me the preview again". Only the bare
      // ground: a tab, a menu or a button keeps its own meaning.
      onClick={(event) => {
        if (!folded) return;
        const target = event.target as HTMLElement;
        if (target === event.currentTarget || target === tabListRef.current) onUnfold?.();
      }}
    >
      {/* The tablist leaves a 4px gap for the drop indicator. */}
      <div
        ref={tabListRef}
        role="tablist"
        aria-label={PREVIEW_COPY.tabList}
        aria-keyshortcuts="Meta+W Control+W Control+Tab Control+Shift+Tab"
        // Rung 3 of the yield ladder (D-32): shrink to the floor, then SCROLL,
        // then collapse into a ▾ — never wrap. The edge that has tabs scrolled
        // past it fades (preview-panel.css), so a cut-off tab reads as more.
        data-scrolled-start={tabListScrolled.start ? '' : undefined}
        data-scrolled-end={tabListScrolled.end ? '' : undefined}
        className="br-tabstrip__scroll flex min-w-0 flex-1 items-center gap-1 overflow-x-auto"
      >
        {tabState.tabs.map((tab) => {
          const TabIcon = iconForArtifact(tab.artifact, loadedKindOf(tab));
          const isActive = tab.id === tabState.activeTabId;
          return (
            // `br-tab` (shared) paints the tab, and its drag rules do the
            // feedback: `data-dragging` dims the tab being carried and
            // `data-dropbefore` draws the insertion hairline on the tab it will
            // land on — the same two attributes ChatTabStrip writes.
            <div
              key={tab.id}
              data-artifact-tab-id={tab.id}
              data-active={isActive ? 'true' : undefined}
              data-dragging={draggedTabId === tab.id ? 'true' : undefined}
              data-dropbefore={dragOverTabId === tab.id ? 'true' : undefined}
              className="br-tab group"
            >
              <button
                ref={isActive ? activeTabButtonRef : undefined}
                type="button"
                role="tab"
                aria-selected={isActive}
                aria-controls={previewContentId}
                onPointerDown={(event) => beginTabPointerDrag(event, tab.id)}
                onClick={() => activateTabFromPointer(tab)}
                // The path is the tooltip (`title`), and the app's tooltip layer
                // would copy a `title` into the aria-label of a control that has
                // none, naming every tab by its full path. The name is the file.
                aria-label={tabLabel(tab)}
                title={tab.artifact ? artifactHoverTitle(tab.artifact) : tabLabel(tab)}
                className="flex h-full min-w-0 flex-1 cursor-grab items-center gap-1.5 text-left active:cursor-grabbing"
              >
                <TabIcon className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span className="br-tab__label min-w-0 flex-1 truncate">{tabLabel(tab)}</span>
              </button>
              <button
                type="button"
                onClick={() => closeTab(tab.id)}
                aria-label={PREVIEW_COPY.closeTab(tabLabel(tab))}
                title={PREVIEW_COPY.closeTab(tabLabel(tab))}
                className={TAB_CLOSE_CLASS}
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>
          );
        })}
      </div>
      {showTabOverflowMenu && (
        // Outside the scroll box, for the reason ChatTabStrip's wrap documents:
        // inside it, the button's own width would keep alive the overflow that
        // summoned it.
        // A native page paints over this menu, so the page hides while it is open.
        <DropdownMenu onOpenChange={onOverflowOpenChange}>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label={PREVIEW_COPY.overflow}
              data-testid="artifact-tab-overflow-trigger"
              className="br-tabstrip__overflow"
            >
              <ChevronDown className="h-4 w-4" aria-hidden="true" />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="max-h-[60vh] w-56 overflow-y-auto">
            {tabState.tabs.map((tab) => {
              const TabIcon = iconForArtifact(tab.artifact, loadedKindOf(tab));
              const isCurrent = tab.id === tabState.activeTabId;
              return (
                <DropdownMenuItem
                  key={tab.id}
                  data-testid={`artifact-tab-overflow-item-${tab.id}`}
                  aria-current={isCurrent ? 'true' : undefined}
                  onSelect={() => activateTab(tab)}
                  className="gap-2"
                >
                  <TabIcon className="h-4 w-4 flex-none" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{tabLabel(tab)}</span>
                  {isCurrent && (
                    // The menus' one selection mark is a trailing check (spec 2.6);
                    // a heavier weight is not one, because Arial draws 500 as 400.
                    <span className={MENU_ROW_TRAILING_CLASS_NAME}>
                      <Check
                        role="img"
                        className="size-4 text-text-default"
                        aria-label={PREVIEW_COPY.currentTab}
                      />
                    </span>
                  )}
                </DropdownMenuItem>
              );
            })}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      <div className="br-preview-actions">{actions}</div>
    </div>
  );
}
