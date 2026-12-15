import { act, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installPanelDesktop, TEST_PANEL } from '../panel/panelTestKit';
import { activeTabOf, currentEntry } from '../panel/panelHistory';
import { panelStore } from '../panel/panelStore';
import { WebPageView } from './WebPageView';

/** The box a website's native page is painted over: it is where the panel says, at every moment. */

const nextFrame = () =>
  act(async () => void (await new Promise((done) => requestAnimationFrame(done))));

afterEach(() => {
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, 'getAnimations');
  Reflect.deleteProperty(window, 'electron');
});

describe('the page’s place', () => {
  it('is followed while the panel slides in, and no longer', async () => {
    const { browser } = installPanelDesktop();
    let left = 92;
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
      () => new DOMRect(left, 80, 480, 500)
    );
    let playState = 'running';
    Object.defineProperty(document, 'getAnimations', {
      configurable: true,
      value: () => [
        {
          get playState() {
            return playState;
          },
          effect: { target: document.body, getComputedTiming: () => ({ endTime: 300 }) },
        },
      ],
    });

    panelStore.openPlace(
      TEST_PANEL,
      { kind: 'web', url: 'https://example.com/', origin: 'person' },
      'Example',
      { newTab: true }
    );
    const tab = activeTabOf(panelStore.get(TEST_PANEL))!;
    await act(async () => {
      render(
        <WebPageView
          panelKey={TEST_PANEL}
          tabId={tab.id}
          entry={currentEntry(tab)!}
          isResizing={false}
        />
      );
    });
    await nextFrame();
    expect(screen.getByTestId('embedded-browser-slot')).toBeInTheDocument();
    const lastLeft = () => {
      const calls = browser.setBounds.mock.calls as unknown as [string, { x: number }][];
      return calls[calls.length - 1]?.[1].x;
    };
    expect(lastLeft()).toBe(92);
    // Nothing tells the box that it moved: the slide is a transform of something around it.
    left = 70;
    await nextFrame();
    await nextFrame();
    expect(lastLeft()).toBe(70);
    left = 60;
    playState = 'finished';
    await nextFrame();
    await nextFrame();
    expect(lastLeft()).toBe(60);
    const settled = browser.setBounds.mock.calls.length;
    left = 10;
    await nextFrame();
    await nextFrame();
    expect(browser.setBounds.mock.calls).toHaveLength(settled);
  });
});
