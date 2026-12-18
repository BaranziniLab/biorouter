import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { toastError } from '../../../toasts';
import { copyToClipboard } from '../../../utils/clipboard';
import { isBrowserSurface } from '../../../utils/surface';
import { dirnameFromPath } from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import { useBarSpec, type BarAction, type BarSpec } from '../panel/barSpec';
import { VIEWER_COPY } from './viewerCopy';

/**
 * A viewer says what only it knows (its view switch, its Copy); what every file has in the `⋯`
 * menu comes from `PreviewBody`, which knows the file. `useViewerBar` puts the two in one spec, so
 * the panel's bar reads the same for every kind (panel.md 8.2).
 */
const FileMenuContext = createContext<BarAction[] | null>(null);

export function FileMenuProvider({
  actions,
  children,
}: {
  actions: BarAction[];
  children: ReactNode;
}) {
  return <FileMenuContext.Provider value={actions}>{children}</FileMenuContext.Provider>;
}

/** The viewer's bar, its own items after the ones every file has. Memoize `spec`. */
export function useViewerBar(spec: BarSpec | null): void {
  const fileMenu = useContext(FileMenuContext);
  useBarSpec(
    useMemo(() => {
      if (!fileMenu?.length) return spec;
      return { ...spec, more: [...fileMenu, ...(spec?.more ?? [])] };
    }, [fileMenu, spec])
  );
}

/** A kind with nothing of its own in the bar: a folder, an unreadable file, a document. */
export function PlainBar() {
  useViewerBar(null);
  return null;
}

/** The bar's Copy for a kind whose content is text. */
export const copyTextAction = (text: string): NonNullable<BarSpec['copy']> => ({
  label: VIEWER_COPY.copyText,
  run: (host) => copyToClipboard(text, host ?? null),
});

/**
 * What `⋯` offers for a file or a folder: Open in its default app, Reveal in Finder, Copy path.
 * A `biorouter serve` page has no file manager and opens no app, so there it offers only the path;
 * so does a file that is not there.
 */
export function fileActions(path: string, kind: 'file' | 'folder' | 'missing'): BarAction[] {
  const actions: BarAction[] = [];
  const onDesktop = kind !== 'missing' && !isBrowserSurface();
  const openInDefaultApp = window.electron?.panelFiles?.openInDefaultApp;
  if (onDesktop && kind === 'file' && openInDefaultApp) {
    actions.push({
      id: 'open-default',
      action: 'open',
      label: VIEWER_COPY.openInDefaultApp,
      run: () => void openInDefaultApp(path),
    });
  }
  if (onDesktop) {
    actions.push({
      id: 'reveal',
      action: 'reveal',
      label:
        window.electron?.platform === 'darwin'
          ? PREVIEW_COPY.revealInFinder
          : PREVIEW_COPY.showInFolder,
      run: () =>
        void window.electron?.openDirectoryInExplorer(
          kind === 'folder' ? path : dirnameFromPath(path)
        ),
    });
  }
  actions.push({
    id: 'copy-path',
    action: 'copy-path',
    label: VIEWER_COPY.copyPath,
    run: () =>
      void copyToClipboard(path, null).then((copied) => {
        if (!copied) toastError({ title: VIEWER_COPY.couldNotCopyPath, msg: VIEWER_COPY.tryAgain });
      }),
  });
  return actions;
}
