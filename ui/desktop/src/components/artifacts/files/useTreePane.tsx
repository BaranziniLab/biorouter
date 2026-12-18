import {
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { resolveArtifactPath } from '../artifactUtils';
import { currentEntry } from '../panel/panelHistory';
import { panelStore } from '../panel/panelStore';
import type { PanelKey, PanelTab } from '../panel/panelTypes';
import { FileTree, type TreeItem } from './FileTree';
import {
  TREE_DEFAULT,
  TREE_MIN,
  TREE_STEP,
  treeFitsBeside,
  treeMaxWidth,
  treeRootFor,
  treeWanted,
  treeWidthIn,
  treeWidthOf,
} from './treeFit';
import './files.css';

/** How long the tree's folder is settled before the tab keeps it: a path that was just opened does
 * not say yet whether it is a folder. */
const KEEP_ROOT_MS = 300;

/** The body's width, 0 until it is measured. Off screen it keeps the width it had. */
function useWidthOf(bodyRef: RefObject<HTMLElement | null>): { width: number; onScreen: boolean } {
  const [size, setSize] = useState({ width: 0, onScreen: false });
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    const measure = () => {
      const width = body.clientWidth;
      setSize((before) =>
        width > 0
          ? before.width === width && before.onScreen
            ? before
            : { width, onScreen: true }
          : before.onScreen
            ? { ...before, onScreen: false }
            : before
      );
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const resizes = new ResizeObserver(measure);
    resizes.observe(body);
    return () => resizes.disconnect();
  }, [bodyRef]);
  return size;
}

/**
 * The file tree of a tab (panel.md 12.1, 12.2): a column beside the content where the panel is
 * wide enough, a layer over it where it is not. It belongs to the tab, so it stays when the tab
 * goes to another file, and it lists the same folder for as long as the file is in it.
 *
 * `bodyRef` is the box that holds `pane` and the content side by side (`position: relative`). Set
 * `inert` on the content while `contentInert`: the tree is over it, and nothing unmounts.
 */
export function useTreePane({
  panelKey,
  tab,
  isFolder,
  bodyRef,
  workingDir,
}: {
  panelKey: PanelKey;
  tab: PanelTab | null;
  isFolder: boolean;
  bodyRef: RefObject<HTMLElement | null>;
  workingDir?: string;
}): {
  available: boolean;
  shown: boolean;
  toggle(): void;
  pane: ReactNode;
  /** The pane's element id while it is shown, for the button that shows it. */
  paneId: string;
  contentInert: boolean;
} {
  const paneId = useId();
  const { width: bodyWidth, onScreen } = useWidthOf(bodyRef);
  const entry = currentEntry(tab);
  const tabId = tab?.id ?? null;
  const place = entry?.place;
  const path =
    place?.kind === 'file' ? (resolveArtifactPath(place.path, workingDir) ?? place.path) : null;
  // `biorouter serve` has no folder read, and only a file or a folder is somewhere on disk.
  const available = path !== null && Boolean(window.electron?.panelFiles);

  const beside = treeFitsBeside(bodyWidth);
  /** The tab the tree lies over. Never saved: a panel dragged wide shows what `tree.open` says. */
  const [overTab, setOverTab] = useState<string | null>(null);
  if (overTab !== null && (beside || overTab !== tabId || !available)) setOverTab(null);
  const wanted = tab !== null && treeWanted(tab.tree.open, isFolder);
  const over = available && bodyWidth > 0 && !beside && overTab === tabId;
  const shown = over || (available && beside && wanted);

  const root = tab && path !== null ? treeRootFor(path, isFolder, tab.tree.root, workingDir) : null;
  const saved = tab ? treeWidthOf(panelStore.get(panelKey).tabs, tab) : TREE_DEFAULT;

  // Kept with the tab while it is shown: the model is told which folder the file was picked in.
  const savedRoot = tab?.tree.root ?? null;
  useEffect(() => {
    if (!shown || tabId === null || root === null || savedRoot === root) return;
    const timer = setTimeout(
      () => panelStore.setTree(panelKey, tabId, { root, width: saved }),
      KEEP_ROOT_MS
    );
    return () => clearTimeout(timer);
  }, [shown, panelKey, tabId, root, saved, savedRoot]);

  /* ---- the layer over the content: focus goes into it and comes back */
  const cameFrom = useRef<HTMLElement | null>(null);
  const wasOver = useRef(false);
  useLayoutEffect(() => {
    if (wasOver.current && !over) {
      const focused = document.activeElement;
      const lost = !focused || focused === document.body || !focused.isConnected;
      if (lost && cameFrom.current?.isConnected) cameFrom.current.focus({ preventScroll: true });
      cameFrom.current = null;
    }
    wasOver.current = over;
  }, [over]);

  const toggle = useCallback(() => {
    if (tabId === null) return;
    if (beside) {
      panelStore.setTree(panelKey, tabId, { open: !wanted });
      return;
    }
    const focused = document.activeElement;
    cameFrom.current = focused instanceof HTMLElement ? focused : null;
    setOverTab((current) => (current === tabId ? null : tabId));
  }, [beside, panelKey, tabId, wanted]);

  const onOpen = useCallback(
    (item: TreeItem, how: { newTab: boolean }) => {
      if (tabId === null) return;
      const next = { kind: 'file' as const, path: item.path };
      if (how.newTab) panelStore.openPlace(panelKey, next, item.name, { newTab: true });
      else panelStore.navigate(panelKey, tabId, next, item.name);
      setOverTab(null);
    },
    [panelKey, tabId]
  );
  const onExpandedChange = useCallback(
    (expanded: string[]) => {
      if (tabId !== null) panelStore.setTree(panelKey, tabId, { expanded });
    },
    [panelKey, tabId]
  );

  useDoubleClickLift(bodyRef, panelKey, tab);

  const pane =
    shown && tab && root !== null ? (
      <TreeColumn
        key={tab.id}
        id={paneId}
        over={over}
        bodyWidth={bodyWidth}
        saved={saved}
        onWidth={(width) => panelStore.setTree(panelKey, tab.id, { root, width })}
        onFold={() => setOverTab(null)}
      >
        <FileTree
          key={root}
          root={root}
          selected={path}
          expanded={tab.tree.expanded}
          onExpandedChange={onExpandedChange}
          onOpen={onOpen}
          visible={onScreen}
          focusFilter={over}
        />
      </TreeColumn>
    ) : null;

  return { available, shown, toggle, pane, paneId, contentInert: over };
}

/** The tree's box and, in a column, the edge that sets its width. */
function TreeColumn({
  id,
  over,
  bodyWidth,
  saved,
  onWidth,
  onFold,
  children,
}: {
  id: string;
  over: boolean;
  bodyWidth: number;
  saved: number;
  onWidth: (width: number) => void;
  onFold: () => void;
  children: ReactNode;
}) {
  /** The width under the pointer while the edge is dragged; the tab keeps it at the end. */
  const [dragged, setDragged] = useState<number | null>(null);
  const drag = useRef<{ x: number; width: number; to: number } | null>(null);
  const width = treeWidthIn(dragged ?? saved, bodyWidth);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    // No text is selected by the drag. The edge takes the focus itself, so the arrows work next.
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { x: event.clientX, width, to: width };
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    const { x, width: from } = drag.current;
    drag.current.to = treeWidthIn(from + event.clientX - x, bodyWidth);
    setDragged(drag.current.to);
  };
  const onPointerEnd = () => {
    if (!drag.current) return;
    const { width: from, to } = drag.current;
    drag.current = null;
    if (to !== from) onWidth(to);
    setDragged(null);
  };
  const onEdgeKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const next = {
      ArrowLeft: width - TREE_STEP,
      ArrowRight: width + TREE_STEP,
      Home: TREE_MIN,
      End: treeMaxWidth(bodyWidth),
    }[event.key];
    if (next === undefined || event.altKey || event.metaKey || event.ctrlKey) return;
    event.preventDefault();
    onWidth(treeWidthIn(next, bodyWidth));
  };

  return (
    <div
      id={id}
      className="br-tree-pane"
      data-testid="file-tree-pane"
      data-over={over ? '' : undefined}
      style={over ? undefined : { width }}
      onKeyDown={(event) => {
        if (!over || event.key !== 'Escape') return;
        // A filter is cleared first; the next press folds the tree.
        if (event.target instanceof HTMLInputElement && event.target.value !== '') return;
        // One press does one thing: the answer goes on (`useStopKey`).
        event.preventDefault();
        event.stopPropagation();
        onFold();
      }}
    >
      {children}
      {!over && (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize files"
          aria-valuenow={width}
          aria-valuemin={TREE_MIN}
          aria-valuemax={treeMaxWidth(bodyWidth)}
          tabIndex={0}
          className="br-tree-edge"
          data-dragging={dragged === null ? undefined : ''}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerEnd}
          onPointerCancel={onPointerEnd}
          onLostPointerCapture={onPointerEnd}
          onDoubleClick={() => onWidth(TREE_DEFAULT)}
          onKeyDown={onEdgeKeyDown}
        />
      )}
    </div>
  );
}

/**
 * A double click opens a new tab (panel.md 3.4) without a wait on the first click: that one goes
 * there at once, and the second takes what it opened to a tab of its own. It is heard on the body,
 * because by the second click another file may be under the pointer. A double click that went
 * nowhere, on a word of a document, is left alone.
 */
function useDoubleClickLift(
  bodyRef: RefObject<HTMLElement | null>,
  panelKey: PanelKey,
  tab: PanelTab | null
): void {
  const front = useRef({ panelKey, tab });
  front.current = { panelKey, tab };
  useEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    let first: { panelKey: PanelKey; tabId: string; entryId: string | undefined } | null = null;
    const moved = () => {
      const now = front.current;
      return (
        first !== null &&
        now.panelKey === first.panelKey &&
        now.tab?.id === first.tabId &&
        currentEntry(now.tab)?.id !== first.entryId
      );
    };
    const onClick = (event: globalThis.MouseEvent) => {
      const { panelKey: key, tab: now } = front.current;
      if (event.detail === 1) {
        first = now ? { panelKey: key, tabId: now.id, entryId: currentEntry(now)?.id } : null;
        return;
      }
      if (event.detail !== 2 || !moved() || !first) return;
      event.preventDefault();
      event.stopPropagation();
      panelStore.liftToNewTab(first.panelKey, first.tabId);
      first = null;
    };
    // The second press would select a word of what the first click opened.
    const onMouseDown = (event: globalThis.MouseEvent) => {
      if (event.detail === 2 && moved()) event.preventDefault();
    };
    body.addEventListener('click', onClick, true);
    body.addEventListener('mousedown', onMouseDown, true);
    return () => {
      body.removeEventListener('click', onClick, true);
      body.removeEventListener('mousedown', onMouseDown, true);
    };
  }, [bodyRef]);
}
