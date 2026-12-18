import { useEffect, type RefObject } from 'react';
import { ARTIFACT_PANEL_ATTR } from '../../utils/tabCycle';
import { isHtmlArtifactPath } from './artifactUtils';
import { activeTabOf, currentEntry } from './panel/panelHistory';
import { panelStore } from './panel/panelStore';
import type { PanelEntry, PanelKey } from './panel/panelTypes';
import { registerPanelAccess, type PanelAccessor } from './panelAccessRegistry';
import { renderedHtmlFrame, renderedHtmlRevision, requestRenderedHtml } from './renderedHtmlReview';

const TEXT_FIELD =
  'textarea, input:not([type]), input:is([type="text"], [type="search"], [type="url"], [type="number"])';

async function matchesFile(path: string, revision: string): Promise<boolean> {
  const preview = await window.electron?.readArtifactFile(path).catch(() => null);
  return preview?.kind === 'html' && preview.revision === revision;
}

/** The entry in front of an open panel: the same object until its place or its opening changes. */
function frontEntry(key: PanelKey): PanelEntry | null {
  const panel = panelStore.get(key);
  return panel.open ? currentEntry(activeTabOf(panel)) : null;
}

/**
 * Lets the model see the tab this chat has in front, as it is on screen. Mounted once by a live
 * chat, never by a replay: a saved chat's panel is another conversation's screen.
 *
 * `active`: the panel is open and this chat is the one in front of its pane.
 */
export function useArtifactPanelAccess({
  panelKey: key,
  sessionId,
  active,
  panelRootRef,
}: {
  panelKey: PanelKey;
  sessionId: string | null | undefined;
  active: boolean;
  panelRootRef: RefObject<HTMLElement | null>;
}): void {
  useEffect(() => {
    if (!sessionId || !active) return;

    const panelElement = () => {
      const root = panelRootRef.current;
      return root?.matches(`[${ARTIFACT_PANEL_ATTR}]`)
        ? root
        : (root?.querySelector<HTMLElement>(`[${ARTIFACT_PANEL_ATTR}]`) ?? null);
    };

    const readRendered: PanelAccessor['readRendered'] = async (maxChars) => {
      const entry = frontEntry(key);
      const panel = panelElement();
      if (!panel || entry?.place.kind !== 'file') return null;
      const { path } = entry.place;
      const revision = renderedHtmlRevision(panel, path);
      const frame = revision ? renderedHtmlFrame(panel, path, revision) : undefined;
      if (!revision || !frame) return null;
      if (
        !(await matchesFile(path, revision)) ||
        frontEntry(key) !== entry ||
        renderedHtmlFrame(panel, path, revision) !== frame
      ) {
        return null;
      }
      const request = requestRenderedHtml(panel, path, revision, maxChars);
      const snapshot = await request?.result;
      if (!request || !snapshot || !request.isCurrent()) return null;
      if (
        !(await matchesFile(path, revision)) ||
        frontEntry(key) !== entry ||
        !request.isCurrent()
      ) {
        return null;
      }
      return { path, revision, ...snapshot };
    };

    const capture: PanelAccessor['capture'] = async () => {
      const entry = frontEntry(key);
      const panel = panelElement();
      // A website is a layer of its own over this window: main pictures it (`panelAgent.page`).
      if (!panel || !entry || entry.place.kind === 'web') return null;

      const drawnAs = panel.querySelector<HTMLElement>('[data-preview-layer="current"]')?.dataset
        .previewFileKind;
      const htmlPath =
        entry.place.kind === 'file' &&
        (drawnAs === 'html' || (drawnAs === undefined && isHtmlArtifactPath(entry.place.path)))
          ? entry.place.path
          : null;
      const revision = htmlPath ? renderedHtmlRevision(panel, htmlPath) : null;
      const frame = htmlPath && revision ? renderedHtmlFrame(panel, htmlPath, revision) : undefined;
      // A page drawn from a file says which version it shows, or it is no evidence of the file: the
      // caller pictures a copy instead.
      if (htmlPath && (!revision || !frame)) return null;
      const verified = htmlPath && revision && frame ? { path: htmlPath, revision, frame } : null;

      const rect = panel.getBoundingClientRect();
      const unchanged = () => {
        const now = panel.getBoundingClientRect();
        return (
          panel.isConnected &&
          frontEntry(key) === entry &&
          // While one tab fades into another the picture would be of both.
          !panel.querySelector('[data-preview-layer="outgoing"]') &&
          now.left === rect.left &&
          now.top === rect.top &&
          now.width === rect.width &&
          now.height === rect.height &&
          (!verified ||
            renderedHtmlFrame(panel, verified.path, verified.revision) === verified.frame)
        );
      };
      if (rect.width <= 0 || rect.height <= 0 || !unchanged()) return null;
      if (verified && !(await matchesFile(verified.path, verified.revision))) return null;
      if (!unchanged()) return null;

      const box = { x: rect.left, y: rect.top, width: rect.width, height: rect.height };
      // Optional on the method too: a `biorouter serve` page has a bridge without it.
      const shot = await window.electron?.captureRegion?.({
        ...box,
        label: 'panel',
        containment: box,
      });
      if (!shot) return null;
      const matches = verified ? await matchesFile(verified.path, verified.revision) : true;
      if (!matches || !unchanged()) {
        window.electron?.deleteTempFile(shot.path);
        return null;
      }
      return verified ? { ...shot, verifiedHtmlRevision: verified.revision } : shot;
    };

    const busy: PanelAccessor['busy'] = () => {
      const panel = panelElement();
      const at = document.activeElement;
      if (!panel) return false;
      if (panel.querySelector('[data-testid="annotation-overlay"]')) return true;
      if (!at || !panel.contains(at)) return false;
      // A box that is only focused, with nothing written, is not being typed in.
      if (at.matches(TEXT_FIELD)) return (at as HTMLInputElement).value.trim() !== '';
      return at instanceof HTMLElement && at.isContentEditable === true;
    };

    return registerPanelAccess(sessionId, { readRendered, capture, busy });
  }, [active, key, panelRootRef, sessionId]);
}
