import { act, render } from '@testing-library/react';
import type { ReactNode } from 'react';
import { vi } from 'vitest';
import { ThemeProvider } from '../../../contexts/ThemeContext';
import type { ArtifactFilePreview } from '../artifactTypes';
import {
  BarSpecGate,
  BarSpecScope,
  useShownBarSpec,
  type BarAction,
  type BarSpec,
} from '../panel/barSpec';
import { activeTabOf, currentEntry } from '../panel/panelHistory';
import { panelStore, resetPanelStoreForTests } from '../panel/panelStore';
import type { PanelKey, PanelPlace } from '../panel/panelTypes';
import type { PreviewState } from '../panel/previewState';
import { usePanel } from '../panel/usePanel';
import { PreviewBody, type PreviewBodyProps } from './PreviewBody';
import { resetShownEntriesForTests } from './viewerEntry';

/** For the viewers' tests only: one panel with one tab, its bar as data, and what `goTo` does. */
export const TEST_PANEL: PanelKey = 'chat:viewers';

export function resetViewersForTests() {
  resetPanelStoreForTests();
  resetShownEntriesForTests();
}

/** The parts of the preload the viewers call. Every one is a mock, so nothing is copied or opened. */
export function installViewerElectron(extra: Record<string, unknown> = {}) {
  const electron = {
    platform: 'darwin',
    copySelectedText: vi.fn(async () => undefined),
    copyImageFile: vi.fn(async () => true),
    copyRegion: vi.fn(async () => true),
    captureRegion: vi.fn(async () => ({ path: '/tmp/area.png', width: 10, height: 10 })),
    saveDataUrlToTemp: vi.fn(async () => ({ id: 'p', filePath: '/tmp/picture.png' })),
    deleteTempFile: vi.fn(),
    openArtifactInBrowser: vi.fn(async () => ({ ok: true })),
    openDirectoryInExplorer: vi.fn(async () => true),
    panelFiles: { openInDefaultApp: vi.fn(async () => true) },
    broadcastThemeChange: vi.fn(),
    on: vi.fn(),
    off: vi.fn(),
    ...extra,
  };
  Object.defineProperty(window, 'electron', { configurable: true, value: electron });
  return electron;
}

export const textFile = (
  path: string,
  text: string,
  extra: Partial<Extract<ArtifactFilePreview, { kind: 'text' | 'html' }>> = {}
): ArtifactFilePreview => ({
  kind: /\.html?$/.test(path) ? 'html' : 'text',
  title: path.split('/').pop()!,
  path,
  mimeType: 'text/plain',
  text,
  size: text.length,
  found: true,
  ...extra,
});

const shownBar: { current: BarSpec | null } = { current: null };

function BarReader() {
  shownBar.current = useShownBarSpec();
  return null;
}

type BodyProps = Partial<Omit<PreviewBodyProps, 'entry' | 'panelKey'>> & { state: PreviewState };

function Panel({ body, around }: { body: BodyProps; around?: (body: ReactNode) => ReactNode }) {
  const entry = currentEntry(activeTabOf(usePanel(TEST_PANEL)));
  if (!entry) return null;
  const content = (
    <PreviewBody
      key={entry.id}
      panelKey={TEST_PANEL}
      entry={entry}
      role="current"
      surface="chat"
      sessionId="session-1"
      isResizing={false}
      onOpenPlace={() => undefined}
      onDirty={() => undefined}
      {...body}
    />
  );
  return (
    <BarSpecScope>
      <BarReader />
      <BarSpecGate detached={false}>{around ? around(content) : content}</BarSpecGate>
    </BarSpecScope>
  );
}

export interface ShownPlace {
  container: HTMLElement;
  entryId: string;
  tabId: string;
  /** The bar the content asks for, as the panel would draw it. */
  bar(): BarSpec | null;
  /** The `⋯` menu's items, by their words. */
  more(): string[];
  item(label: string): BarAction;
  /** Picks a view in the bar's switch. */
  choose(value: string): void;
  goTo(at: Parameters<typeof panelStore.goTo>[2]): void;
  update(body: Partial<BodyProps>): void;
  unmount(): void;
}

/** Opens `place` in the test panel (or shows the tab that already has it) and draws it. */
export function showPlace(
  place: PanelPlace,
  body: BodyProps,
  around?: (body: ReactNode) => ReactNode
): ShownPlace {
  const title = place.kind === 'file' ? place.path.split('/').pop()! : 'Untitled';
  const { tabId } = panelStore.openPlace(TEST_PANEL, place, title);
  const entryId = currentEntry(activeTabOf(panelStore.get(TEST_PANEL)))!.id;
  let current = body;
  const tree = () => (
    <ThemeProvider>
      <Panel body={current} around={around} />
    </ThemeProvider>
  );
  const view = render(tree());
  const shown: ShownPlace = {
    container: view.container,
    entryId,
    tabId,
    bar: () => shownBar.current,
    more: () => (shownBar.current?.more ?? []).map((action) => action.label),
    item: (label) => {
      const action = shownBar.current?.more?.find((one) => one.label === label);
      if (!action) throw new Error(`no "${label}" in: ${shown.more().join(', ')}`);
      return action;
    },
    choose: (value) => act(() => shownBar.current?.view?.onChange(value)),
    goTo: (at) => act(() => panelStore.goTo(TEST_PANEL, tabId, at)),
    update: (patch) => {
      current = { ...current, ...patch };
      view.rerender(tree());
    },
    unmount: view.unmount,
  };
  return shown;
}

/** Draws a file the way a panel tab does. */
export const showFile = (
  file: ArtifactFilePreview,
  extra: Partial<BodyProps> = {},
  line?: number
) =>
  showPlace(
    { kind: 'file', path: file.path, ...(line === undefined ? {} : { line }) },
    { state: { kind: 'file', preview: file }, ...extra }
  );
