import { type RefObject, useCallback, useEffect, useSyncExternalStore } from 'react';
import type { ArtifactSource } from '../artifactTypes';
import { rememberArtifact } from './artifactBodies';
import { panelStore } from './panelStore';
import { placeFromArtifact, titleFromArtifact } from './placeFromArtifact';
import type { ChatPanel, EntryView, PanelKey } from './panelTypes';

/** One chat's panel, kept current. */
export function usePanel(key: PanelKey): ChatPanel {
  const subscribe = useCallback(
    (listener: () => void) => panelStore.subscribe(key, listener),
    [key]
  );
  const read = useCallback(() => panelStore.get(key), [key]);
  return useSyncExternalStore(subscribe, read, read);
}

/**
 * How an entry was last looked at, and the function that records it. Writing it re-renders
 * nothing: a viewer reads it once when it mounts.
 */
export function useEntryView(entryId: string): [EntryView, (patch: EntryView) => void] {
  const note = useCallback((patch: EntryView) => panelStore.noteView(entryId, patch), [entryId]);
  return [panelStore.view(entryId), note];
}

/**
 * Opens a source from the chat in a panel (panel.md 3.5): a card, a file link, a page the
 * agent wrote. The source is remembered so the panel can show it again after a reload.
 */
export function openSourceInPanel(key: PanelKey, artifact: ArtifactSource): void {
  if (
    artifact.kind !== 'file' &&
    artifact.kind !== 'externalUrl' &&
    artifact.kind !== 'decisions'
  ) {
    rememberArtifact(artifact);
  }
  panelStore.openPlace(key, placeFromArtifact(artifact), titleFromArtifact(artifact));
}

/**
 * A replay's panel key (a saved or shared transcript, the Skills page): never saved, and gone one
 * tick after its host leaves.
 */
export function useReplayPanelKey(key: PanelKey): PanelKey {
  useEffect(() => panelStore.attach(key, {}), [key]);
  return key;
}

/**
 * What scrolls an entry's content. Until each viewer keeps its own scroll through `useEntryView`
 * (the viewers lane, step 3), the panel keeps it for them: a text file, a table or a notebook
 * (`data-preview-scroller`, `.br-paper-scroll`) and a document (`.artifact-document-scroll`). An
 * image's zoom box is left out (its zoom is not kept yet), and so is a frame, whose scroll is
 * inside its own document.
 */
export const ENTRY_SCROLLER_SELECTOR =
  '[data-preview-scroller], .br-paper-scroll, .artifact-document-scroll';
/** How long a kept position is waited for while the content arrives (a PDF draws page by page). */
export const SCROLL_RESTORE_MS = 3000;
/**
 * How long a put-back position must hold before it counts as kept. A viewer that mounts puts its
 * own scroller at the top (TextFile keeps one position per view), and a development build mounts
 * it twice, so a position put back once can be moved again a moment later.
 */
export const SCROLL_SETTLE_MS = 250;

/** The front layer's scroller, or null while it has none or shows a folder. */
function entryScroller(body: HTMLElement): HTMLElement | null {
  const layer = body.querySelector<HTMLElement>('[data-preview-layer="current"]');
  // A folder keeps a file's preview beside its tree; neither is the folder's own scroll.
  if (!layer || layer.querySelector('[data-preview-opaque]')) return null;
  return layer.querySelector<HTMLElement>(ENTRY_SCROLLER_SELECTOR);
}

const near = (a: number, b: number) => Math.abs(a - b) <= 1;

/**
 * Keeps the front entry's scroll in the store and puts it back when the entry is shown again:
 * after another tab, another chat, a closed panel or a reload. Writing it re-renders nothing.
 * The position is put back as the content arrives and held until it settles, and given up after
 * `SCROLL_RESTORE_MS` or as soon as the person scrolls, clicks or types, so it never fights them.
 */
export function useEntryScroll(
  bodyRef: RefObject<HTMLElement | null>,
  entryId: string | null
): void {
  useEffect(() => {
    const body = bodyRef.current;
    if (!body || !entryId) return;
    const saved = panelStore.view(entryId).scroll;
    let restoring = Boolean(saved && (saved.top > 0 || saved.left > 0));
    /** Where this hook last put the scroller, so its own scroll is not taken for the person's. */
    let applied: { top: number; left: number } | null = null;
    const observed = new Set<Element>();
    const mutations = new MutationObserver(() => attempt());
    const resizes =
      typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => attempt());
    // What the person does to move a scroller: after any of these, their position wins.
    const intents = ['wheel', 'pointerdown', 'keydown', 'touchstart'] as const;
    let giveUp: ReturnType<typeof setTimeout> | null = null;
    let settle: ReturnType<typeof setTimeout> | null = null;

    function stopRestoring() {
      if (!restoring) return;
      restoring = false;
      mutations.disconnect();
      resizes?.disconnect();
      if (giveUp !== null) clearTimeout(giveUp);
      if (settle !== null) clearTimeout(settle);
      for (const intent of intents) body?.removeEventListener(intent, stopRestoring, true);
    }

    function attempt() {
      if (!restoring || !saved || !body) return;
      const scroller = entryScroller(body);
      if (!scroller) return;
      for (const element of [scroller, scroller.firstElementChild]) {
        if (element && resizes && !observed.has(element)) {
          observed.add(element);
          resizes.observe(element);
        }
      }
      if (!near(scroller.scrollTop, saved.top)) scroller.scrollTop = saved.top;
      if (!near(scroller.scrollLeft, saved.left)) scroller.scrollLeft = saved.left;
      applied = { top: scroller.scrollTop, left: scroller.scrollLeft };
      if (settle !== null) clearTimeout(settle);
      settle =
        near(applied.top, saved.top) && near(applied.left, saved.left)
          ? setTimeout(settled, SCROLL_SETTLE_MS)
          : null;
    }

    /** The settle window has passed: done if the position held, else put it back again. */
    function settled() {
      settle = null;
      const scroller = body ? entryScroller(body) : null;
      const moved =
        !!scroller &&
        !!saved &&
        (!near(scroller.scrollTop, saved.top) || !near(scroller.scrollLeft, saved.left));
      if (moved) attempt();
      else stopRestoring();
    }

    const onScroll = (event: Event) => {
      const scroller = entryScroller(body);
      if (!scroller || event.target !== scroller) return;
      const now = { top: scroller.scrollTop, left: scroller.scrollLeft };
      if (restoring) {
        // Not the person (anything they do ends the restore first): the content or a viewer
        // moved it, so it goes back.
        if (!applied || !near(now.top, applied.top) || !near(now.left, applied.left)) attempt();
        return;
      }
      panelStore.noteView(entryId, { scroll: now });
    };

    // Scroll does not bubble, but it is captured on the way down.
    body.addEventListener('scroll', onScroll, true);
    if (restoring) {
      for (const intent of intents) body.addEventListener(intent, stopRestoring, true);
      mutations.observe(body, { childList: true, subtree: true });
      giveUp = setTimeout(stopRestoring, SCROLL_RESTORE_MS);
      attempt();
    }
    return () => {
      body.removeEventListener('scroll', onScroll, true);
      stopRestoring();
    };
  }, [bodyRef, entryId]);
}
