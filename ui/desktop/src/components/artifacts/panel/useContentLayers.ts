import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { DUR } from '../../../styles/motion';
import type { PanelEntry } from './panelTypes';
import { canCrossfadeLayers, type PreviewState } from './previewState';

/** What one layer of the body shows. An outgoing one is what it showed last, kept for its exit. */
export interface ContentLayer {
  entry: PanelEntry;
  state: PreviewState;
  /** Goes up when the same content is drawn again (`usePanelContent`). */
  draw: number;
}

/**
 * THE SWITCH (spec 3.8). Each entry renders in its own layer, keyed by that
 * entry, so a switch mounts the incoming one and keeps the outgoing one's DOM
 * — not a re-render of it, its own instance — for one 125ms exit while the
 * incoming layer rises 8px and fades in over 175ms. Derived during render
 * (React's "adjust state when a prop changes"), so the outgoing layer is part
 * of the very commit that switches: there is no frame with neither.
 *
 * The first content a panel shows does NOT animate: the body's own entrance
 * (`usePreviewMotion`) already brings it in. A website never crossfades — its
 * native view cannot fade — and neither does an empty tab, whose field is the
 * bar's. Nothing crossfades without a real engine or under reduced motion.
 */
export function useContentLayers(current: ContentLayer) {
  const { id } = current.entry;
  const shownRef = useRef<ContentLayer | null>(null);
  const contentShownRef = useRef(false);
  const [layers, setLayers] = useState<{
    id: string;
    animate: boolean;
    outgoing: ContentLayer | null;
  }>(() => ({ id, animate: false, outgoing: null }));
  if (layers.id !== id) {
    const shown = shownRef.current;
    const outgoing =
      shown && shown.entry.id === layers.id && fades(shown) && canCrossfadeLayers() ? shown : null;
    setLayers({ id, animate: contentShownRef.current, outgoing });
  }
  useLayoutEffect(() => {
    shownRef.current = current;
    if (current.state.kind !== 'loading') contentShownRef.current = true;
  });
  useEffect(() => {
    if (!layers.outgoing) return;
    const timer = window.setTimeout(
      () => setLayers((now) => (now.outgoing ? { ...now, outgoing: null } : now)),
      DUR.fast
    );
    return () => window.clearTimeout(timer);
  }, [layers.outgoing]);

  return layers;
}

function fades({ entry, state }: ContentLayer): boolean {
  return entry.place.kind !== 'web' && entry.place.kind !== 'start' && state.kind !== 'loading';
}
