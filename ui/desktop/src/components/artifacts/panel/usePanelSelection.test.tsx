import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { panelStore, resetPanelStoreForTests, setPageFacts } from './panelStore';
import type { PanelKey } from './panelTypes';
import { PAGE_SELECTION_MS, usePanelSelection } from './usePanelSelection';

/** A chat beside its panel: the panel's bar and content, and the composer. */
const PAGE = `
  <p id="answer">An answer</p>
  <aside data-br-panel-artifact="">
    <div id="bar">counts.csv</div>
    <div data-preview-layer="current"><p id="row">gene_a and gene_b</p></div>
  </aside>
  <textarea id="composer"></textarea>`;

const file = (name: string) => ({ kind: 'file' as const, path: `/work/${name}` });
const at = (id: string) => document.getElementById(id)!;
const selection = vi.fn<(viewId: string) => Promise<string | null>>();

function select(id: string | null) {
  const range = document.getSelection()!;
  range.removeAllRanges();
  if (id) range.selectAllChildren(at(id));
  act(() => void document.dispatchEvent(new Event('selectionchange')));
}

function host(key: PanelKey = 'chat:a') {
  const root = { current: document.body };
  return renderHook(({ panelKey }) => usePanelSelection(panelKey, root), {
    initialProps: { panelKey: key },
  });
}

beforeEach(() => {
  resetPanelStoreForTests();
  document.body.innerHTML = PAGE;
  selection.mockReset();
  Object.assign(window, { electron: { embeddedBrowser: { selection } } });
});
afterEach(() => {
  select(null);
  vi.useRealTimers();
});

describe('usePanelSelection', () => {
  it('gives what is selected in the panel’s content, once', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('counts.csv'), 'counts.csv');
    const { result: take } = host();
    expect(take.current()).toBeNull();
    select('row');
    expect(take.current()).toMatchObject({ tabId, text: 'gene_a and gene_b' });
    expect(take.current()).toBeNull();
  });

  it('leaves out the chat, the composer and the panel’s own bar', () => {
    panelStore.openPlace('chat:a', file('counts.csv'), 'counts.csv');
    const { result: take } = host();
    for (const id of ['answer', 'bar']) {
      select(id);
      expect(take.current(), id).toBeNull();
    }
  });

  it('keeps it when a click in the composer takes the selection away', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('counts.csv'), 'counts.csv');
    const { result: take } = host();
    select('row');
    at('composer').focus();
    select(null);
    expect(take.current()).toMatchObject({ tabId, text: 'gene_a and gene_b' });
  });

  it('forgets it when the person selects something else or clicks it away', () => {
    panelStore.openPlace('chat:a', file('counts.csv'), 'counts.csv');
    const { result: take } = host();
    select('row');
    select('answer');
    expect(take.current()).toBeNull();
    select('row');
    select(null);
    expect(take.current()).toBeNull();
  });

  it('gives none of a tab that is hidden, not in front, or in a closed panel', () => {
    const { tabId } = panelStore.openPlace('chat:a', file('counts.csv'), 'counts.csv');
    const { result: take } = host();
    select('row');
    panelStore.setHidden('chat:a', tabId, true);
    expect(take.current()).toBeNull();
    panelStore.setHidden('chat:a', tabId, false);

    select('row');
    panelStore.closePanel('chat:a');
    expect(take.current()).toBeNull();
    panelStore.openPanel('chat:a');

    select('row');
    panelStore.navigate('chat:a', tabId, file('notes.md'), 'notes.md');
    expect(take.current()).toBeNull();

    select('row');
    panelStore.openPlace('chat:a', file('other.csv'), 'other.csv', { newTab: true });
    expect(take.current()).toBeNull();
  });

  it('goes with a new chat’s panel from Home to the chat', () => {
    const { tabId } = panelStore.openPlace('tab:home', file('counts.csv'), 'counts.csv');
    const home = host('tab:home');
    select('row');
    at('composer').focus();
    select(null);
    panelStore.adopt('tab:home', 'new');
    home.unmount();
    const { result: take } = host('chat:new');
    expect(take.current()).toMatchObject({ tabId, text: 'gene_a and gene_b' });
  });
});

describe('a website in front', () => {
  const open = () => {
    const place = { kind: 'web' as const, url: 'https://example.com/', origin: 'person' as const };
    setPageFacts(() => ({ viewId: 'v1', url: place.url, title: 'Example', managedApp: false }));
    return panelStore.openPlace('chat:a', place, 'Example').tabId;
  };

  it('is asked what is selected in it', async () => {
    const tabId = open();
    selection.mockResolvedValue('  A sentence.  ');
    await expect(host().result.current()).resolves.toMatchObject({
      tabId,
      text: 'A sentence.',
      url: 'https://example.com/',
    });
    expect(selection).toHaveBeenCalledWith('v1');
  });

  it('never holds a message for longer than a tenth of a second', async () => {
    vi.useFakeTimers();
    open();
    selection.mockReturnValue(new Promise(() => {}));
    const taken = host().result.current();
    await vi.advanceTimersByTimeAsync(PAGE_SELECTION_MS);
    await expect(taken).resolves.toBeNull();
    expect(PAGE_SELECTION_MS).toBe(100);
  });

  it('gives nothing when it says nothing or cannot answer', async () => {
    open();
    const { result: take } = host();
    selection.mockResolvedValueOnce(null).mockRejectedValueOnce(new Error('page ended'));
    await expect(take.current()).resolves.toBeNull();
    await expect(take.current()).resolves.toBeNull();
  });

  it('is not asked at all while its tab is hidden from the agent', () => {
    panelStore.setHidden('chat:a', open(), true);
    expect(host().result.current()).toBeNull();
    expect(selection).not.toHaveBeenCalled();
  });
});
