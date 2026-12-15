import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../utils';
import { BarSpecGate, BarSpecScope } from './panel/barSpec';

// The controls every bar keeps live in `panel/panelControls.tsx` (panel.md 8.1).
// Re-exported so importers of this file keep working until step 3 deletes it.
export {
  PreviewIconButton,
  PreviewMoreMenu,
  PreviewPanelPresence,
  PreviewSkeleton,
  PreviewTip,
} from './panel/panelControls';

/**
 * THE PREVIEW BAR (spec 3.8): one 32px row under the tab strip, the same for
 * every kind of artifact, so the panel speaks with one voice.
 *
 * The bar is rendered by `ArtifactViewer` from the artifact's own metadata —
 * its name and path — BEFORE the content loads, so a tab switch or a slow read
 * never takes it away. What only the content knows (a line count, a table's
 * shape, a Copy, the Preview/Raw switch) the content PORTALS into the bar's two
 * slots with `<PreviewBarMeta>` and `<PreviewBarActions>`. Each preview kind
 * keeps owning its own state; the bar only gives it somewhere to stand.
 *
 *   [ name ] [ meta … ]                                [ actions ]
 *
 * The bar's horizontal padding is the paper inset (`preview-panel.css`), so its
 * first glyph sits on the same left edge as the prose, the code text and the
 * table's first column beneath it.
 */

type PreviewBarSlots = { meta: HTMLElement | null; actions: HTMLElement | null };

type PreviewBarScopeValue = {
  slots: PreviewBarSlots;
  setMetaSlot: (node: HTMLElement | null) => void;
  setActionsSlot: (node: HTMLElement | null) => void;
};

const PreviewBarScopeContext = createContext<PreviewBarScopeValue | null>(null);

/**
 * Owns the bar's slots for one panel. Wrap the bar AND the content in it: the
 * bar registers its slot elements, the content portals into them.
 */
export function PreviewBarScope({ children }: { children: ReactNode }) {
  const [slots, setSlots] = useState<PreviewBarSlots>({ meta: null, actions: null });
  // A callback ref runs in the commit, and a state update there re-renders
  // before the browser paints: the slot is filled in the bar's first frame.
  const setMetaSlot = useCallback(
    (node: HTMLElement | null) =>
      setSlots((current) => (current.meta === node ? current : { ...current, meta: node })),
    []
  );
  const setActionsSlot = useCallback(
    (node: HTMLElement | null) =>
      setSlots((current) => (current.actions === node ? current : { ...current, actions: node })),
    []
  );
  const value = useMemo(
    () => ({ slots, setMetaSlot, setActionsSlot }),
    [slots, setMetaSlot, setActionsSlot]
  );
  // The data bar's scope rides along, so a viewer that already declares its bar
  // with `useBarSpec` is gated by the same layers (panel.md 8.1).
  return (
    <PreviewBarScopeContext.Provider value={value}>
      <BarSpecScope>{children}</BarSpecScope>
    </PreviewBarScopeContext.Provider>
  );
}

/**
 * Wraps every layer of the body, and gives the bar to the layer being shown.
 * A tab switch keeps the outgoing tab's DOM for one 125ms fade, and its
 * `PreviewBarMeta` and `PreviewBarActions` portal into the bar, which is OUTSIDE
 * the layer: without this the bar held the outgoing tab's count, Copy and view
 * switch beside the incoming tab's for those frames (measured: two Copy buttons
 * and two switches at once). A `detached` layer puts nothing into the bar.
 *
 * It is rendered for the current layer too, with `detached` false, so a layer
 * that turns from current to outgoing changes a context value and nothing else:
 * its subtree keeps the same shape, so React does not remount it, and a frame
 * does not reload or a page re-render while it fades.
 */
export function PreviewBarGate({ detached, children }: { detached: boolean; children: ReactNode }) {
  const scope = useContext(PreviewBarScopeContext);
  return (
    <PreviewBarScopeContext.Provider value={detached ? null : scope}>
      <BarSpecGate detached={detached}>{children}</BarSpecGate>
    </PreviewBarScopeContext.Provider>
  );
}

/** The content's metadata (`300 lines`, `500 of 620 rows`), shown in the bar. */
export function PreviewBarMeta({ children }: { children: ReactNode }) {
  const scope = useContext(PreviewBarScopeContext);
  if (!scope?.slots.meta) return null;
  return createPortal(children, scope.slots.meta);
}

/** The content's controls (Copy, the view switch), shown at the bar's right edge. */
export function PreviewBarActions({ children }: { children: ReactNode }) {
  const scope = useContext(PreviewBarScopeContext);
  if (!scope?.slots.actions) return null;
  return createPortal(children, scope.slots.actions);
}

export function PreviewBar({
  name,
  path,
  className,
}: {
  /** The artifact's name: a file's basename, a figure's title. */
  name: string;
  /** The full path or URL, shown on hover. A machine string, so never on the row itself. */
  path?: string;
  className?: string;
}) {
  const scope = useContext(PreviewBarScopeContext);
  return (
    <div data-testid="artifact-status-strip" className={cn('br-preview-bar', className)}>
      <span
        className="br-preview-bar__name text-preview"
        title={path && path !== name ? path : undefined}
      >
        {name}
      </span>
      <span ref={scope?.setMetaSlot} className="br-preview-bar__meta" />
      <span ref={scope?.setActionsSlot} className="br-preview-bar__actions" />
    </div>
  );
}
