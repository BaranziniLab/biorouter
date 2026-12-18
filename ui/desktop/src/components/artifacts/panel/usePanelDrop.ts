import { useEffect, useRef, useState, type DragEvent } from 'react';
import { toastError } from '../../../toasts';
import { PREVIEW_COPY } from '../copy';
import { siteTarget } from './locationTarget';
import { activeTabOf, currentEntry } from './panelHistory';
import { panelStore } from './panelStore';
import type { PanelKey, PanelPlace } from './panelTypes';
import { baseName } from './placeFromArtifact';

/** The most files one drop opens. */
const DROP_MAX = 10;

const carries = (data: DataTransfer | null) =>
  Boolean(data && (data.types.includes('Files') || data.types.includes('text/uri-list')));

/** The first web address of a dropped link. */
export function droppedAddress(list: string): string | null {
  for (const line of list.split(/\r?\n/)) {
    const text = line.trim();
    if (!text || text.startsWith('#')) continue;
    try {
      const url = new URL(text);
      if (url.protocol === 'http:' || url.protocol === 'https:') return url.href;
    } catch {
      // Not an address: look at the next line.
    }
  }
  return null;
}

/** Opens what was dropped: the first in an empty tab when one is in front, the rest in new tabs. */
function open(key: PanelKey, place: PanelPlace, title: string) {
  const tab = activeTabOf(panelStore.get(key));
  if (tab && currentEntry(tab)?.place.kind === 'start') {
    panelStore.navigate(key, tab.id, place, title);
  } else {
    panelStore.openPlace(key, place, title, { newTab: true });
  }
}

/**
 * A file, a folder or a link dropped anywhere on the panel opens in it (panel.md 10). Main grants
 * the dropped file; the panel only names it. While something is dragged over the window, `shield`
 * says to draw a layer over the panel, because a figure's frame would take the drop for itself.
 */
export function usePanelDrop(panelKey: PanelKey, enabled: boolean) {
  const [shield, setShield] = useState(false);
  const [over, setOver] = useState(false);
  const grant = window.electron?.panelFiles?.grantDropped;
  const takes = enabled && Boolean(grant);
  const depth = useRef(0);

  useEffect(() => {
    if (!takes) return;
    const start = (event: globalThis.DragEvent) => {
      if (carries(event.dataTransfer)) setShield(true);
    };
    const end = () => {
      depth.current = 0;
      setShield(false);
      setOver(false);
    };
    // Out of the window: nothing is entered next.
    const leave = (event: globalThis.DragEvent) => {
      if (event.relatedTarget === null) end();
    };
    window.addEventListener('dragenter', start);
    window.addEventListener('dragleave', leave);
    window.addEventListener('dragend', end);
    window.addEventListener('drop', end, true);
    return () => {
      window.removeEventListener('dragenter', start);
      window.removeEventListener('dragleave', leave);
      window.removeEventListener('dragend', end);
      window.removeEventListener('drop', end, true);
      end();
    };
  }, [takes]);

  const drop = async (data: DataTransfer) => {
    const files = [...data.files].slice(0, DROP_MAX);
    const address = files.length === 0 ? droppedAddress(data.getData('text/uri-list')) : null;
    if (address) {
      const site = siteTarget(address);
      if ('place' in site) open(panelKey, site.place, site.title);
      return;
    }
    for (const file of files) {
      const path = await grant?.(file).catch(() => null);
      if (path) open(panelKey, { kind: 'file', path }, baseName(path));
      else
        toastError({
          title: PREVIEW_COPY.couldNotOpenDropped(file.name),
          msg: PREVIEW_COPY.tryAgain,
        });
    }
  };

  const handlers = takes
    ? {
        onDragEnter: (event: DragEvent) => {
          if (!carries(event.dataTransfer)) return;
          depth.current += 1;
          setOver(true);
        },
        onDragOver: (event: DragEvent) => {
          if (!carries(event.dataTransfer)) return;
          event.preventDefault();
          event.stopPropagation();
          event.dataTransfer.dropEffect = 'copy';
        },
        onDragLeave: () => {
          depth.current = Math.max(0, depth.current - 1);
          if (depth.current === 0) setOver(false);
        },
        onDrop: (event: DragEvent) => {
          if (!carries(event.dataTransfer)) return;
          event.preventDefault();
          event.stopPropagation();
          void drop(event.dataTransfer);
        },
      }
    : {};
  return { shield: takes && shield, over: takes && over, handlers };
}
