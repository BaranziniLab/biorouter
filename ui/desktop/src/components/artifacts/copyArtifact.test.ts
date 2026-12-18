import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Component } from '../../a2ui/protocol';
import type { ArtifactSource } from './artifactTypes';
import { artifactCopyKind, copyArtifact, copyText, viewCopyKind, viewText } from './copyArtifact';

/** Nothing here reaches the real clipboard: both writers are stand-ins. */
const copyRegion = vi.fn(async () => true);
const copySelectedText = vi.fn(async () => {});

const view = (component: string): ArtifactSource => ({
  kind: 'view',
  key: `view:m1/0/s#${component}`,
  title: 'View',
  componentId: 'v',
  surface: {
    surfaceId: 's',
    catalogId: 'biorouter:science:v1',
    components: new Map([['v', { id: 'v', component }]]),
    dataModel: {},
  },
});
const page: ArtifactSource = { kind: 'html', title: 'Yield', html: '<p>plot</p>' };

/** A block with its body laid out at `box`, as jsdom lays nothing out. */
function body(box: { left: number; top: number; width: number; height: number }) {
  document.body.innerHTML = '<figure data-figure-block><div id="body"></div></figure>';
  const element = document.querySelector<HTMLElement>('#body')!;
  element.getBoundingClientRect = () =>
    ({
      ...box,
      x: box.left,
      y: box.top,
      right: box.left + box.width,
      bottom: box.top + box.height,
    }) as DOMRect;
  element.scrollIntoView = vi.fn();
  return element;
}

beforeEach(() => {
  copyRegion.mockReset().mockResolvedValue(true);
  copySelectedText.mockClear();
  window.electron = { copyRegion, copySelectedText } as unknown as typeof window.electron;
});
afterEach(() => {
  document.body.innerHTML = '';
});

describe('what Copy takes', () => {
  it('is a picture of a figure and a chart, and the words of a table, code and a file', () => {
    expect(artifactCopyKind(page)).toBe('picture');
    expect(artifactCopyKind(view('BarChart'))).toBe('picture');
    for (const words of ['DataFrameViewer', 'CodePreview', 'ArtifactViewer'])
      expect(artifactCopyKind(view(words))).toBe('text');
    expect(artifactCopyKind({ kind: 'file', title: 'a.md', path: '/a.md' })).toBe('text');
  });

  it('is words everywhere in a browser, which takes no picture of a page', () => {
    window.electron = { copySelectedText } as unknown as typeof window.electron;
    expect(artifactCopyKind(page)).toBe('text');
    expect(viewCopyKind('BarChart')).toBe('text');
  });
});

describe('copying a picture', () => {
  it('takes the box on screen in whole pixels, with the controls out of it', async () => {
    const element = body({ left: 20.4, top: 60.2, width: 500, height: 300 });
    copyRegion.mockImplementation(async () => {
      expect(element.parentElement!.dataset.capturing).toBe('');
      return true;
    });
    await expect(
      copyArtifact({ kind: 'picture', body: element, text: () => 'words' })
    ).resolves.toBe(true);
    expect(copyRegion).toHaveBeenCalledExactlyOnceWith({ x: 21, y: 61, width: 499, height: 299 });
    expect(element.parentElement).not.toHaveAttribute('data-capturing');
    expect(element.scrollIntoView).not.toHaveBeenCalled();
    expect(copySelectedText).not.toHaveBeenCalled();
  });

  it('brings a figure into view before it is taken, and takes no more than the window', async () => {
    const element = body({ left: 0, top: -50, width: 400, height: 300 });
    await copyArtifact({ kind: 'picture', body: element, text: () => '' });
    expect(element.scrollIntoView).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' });
    expect(copyRegion).toHaveBeenCalledWith({ x: 0, y: 0, width: 400, height: 250 });
  });

  it('says that it failed, and puts nothing else on the clipboard', async () => {
    const element = body({ left: 0, top: 0, width: 400, height: 300 });
    for (const refuse of [async () => false, async () => Promise.reject(new Error('refused'))]) {
      copyRegion.mockImplementation(refuse as () => Promise<boolean>);
      await expect(
        copyArtifact({ kind: 'picture', body: element, text: () => 'words' })
      ).resolves.toBe(false);
    }
    const away = body({ left: 5000, top: 0, width: 400, height: 300 });
    copyRegion.mockClear();
    await expect(copyArtifact({ kind: 'picture', body: away, text: () => 'words' })).resolves.toBe(
      false
    );
    expect(copyRegion).not.toHaveBeenCalled();
    expect(copySelectedText).not.toHaveBeenCalled();
  });
});

describe('copying words', () => {
  const item = (component: string, more: object) => ({ id: 'v', component, ...more }) as Component;

  it('writes a table as tab separated rows, with no break inside a cell', () => {
    expect(
      viewText(
        item('DataFrameViewer', {
          columns: ['Arm', 'n'],
          rows: [
            ['one\ttwo\nthree', 4],
            [null, 0],
          ],
        })
      )
    ).toBe('Arm\tn\none two three\t4\n\t0');
  });

  it('writes code as code, and a chart as its title and what is said about it', () => {
    expect(viewText(item('CodePreview', { code: 'x <- 1\n' }))).toBe('x <- 1\n');
    expect(viewText(item('BarChart', { caption: 'By floor.' }), 'Desks')).toBe('Desks\nBy floor.');
  });

  it('never says it copied nothing', async () => {
    await expect(copyText('')).resolves.toBe(false);
    copySelectedText.mockRejectedValueOnce(new Error('no'));
    await expect(copyText('words')).resolves.toBe(false);
    await expect(copyText('words')).resolves.toBe(true);
  });
});
