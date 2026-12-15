import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { DUR } from '../../../styles/motion';
import type { ArtifactSource } from '../artifactTypes';
import {
  canCrossfadeLayers,
  isLivePagePreview,
  type OutgoingLayer,
  type PreviewState,
} from './previewState';

/**
 * THE SWITCH (spec 3.8). Each source renders in its own layer, keyed by that
 * source, so a switch mounts the incoming tab and keeps the outgoing tab's DOM
 * — not a re-render of it, its own instance — for one 125ms exit while the
 * incoming layer rises 8px and fades in over 175ms. Derived during render
 * (React's "adjust state when a prop changes"), so the outgoing layer is part
 * of the very commit that switches: there is no frame with neither.
 *
 * The first content a panel shows does NOT animate: the body's own entrance
 * (`usePreviewMotion`) already brings it in. A live page never crossfades — its
 * native view cannot fade — and nothing crossfades without a real engine or
 * under reduced motion.
 */
export function useContentLayers({
  activeSourceKey,
  activeArtifact,
  visiblePreview,
  isBrowsingArtifact,
}: {
  activeSourceKey: string | null;
  activeArtifact: ArtifactSource | null;
  visiblePreview: PreviewState;
  isBrowsingArtifact: (candidate: ArtifactSource | null | undefined) => boolean;
}) {
  const shownLayerRef = useRef<OutgoingLayer | null>(null);
  const contentShownRef = useRef(false);
  const [layers, setLayers] = useState<{
    key: string | null;
    animate: boolean;
    outgoing: OutgoingLayer | null;
  }>(() => ({ key: activeSourceKey, animate: false, outgoing: null }));
  if (layers.key !== activeSourceKey) {
    const shown = shownLayerRef.current;
    const outgoing =
      shown &&
      shown.key === layers.key &&
      shown.preview.kind !== 'loading' &&
      !isLivePagePreview(shown.preview, isBrowsingArtifact(shown.artifact)) &&
      canCrossfadeLayers()
        ? shown
        : null;
    setLayers({ key: activeSourceKey, animate: contentShownRef.current, outgoing });
  }
  useLayoutEffect(() => {
    if (!activeSourceKey || !activeArtifact) return;
    shownLayerRef.current = {
      key: activeSourceKey,
      preview: visiblePreview,
      artifact: activeArtifact,
    };
    if (visiblePreview.kind !== 'loading') contentShownRef.current = true;
  });
  useEffect(() => {
    if (!layers.outgoing) return;
    const timer = window.setTimeout(
      () => setLayers((current) => (current.outgoing ? { ...current, outgoing: null } : current)),
      DUR.fast
    );
    return () => window.clearTimeout(timer);
  }, [layers.outgoing]);

  return layers;
}
