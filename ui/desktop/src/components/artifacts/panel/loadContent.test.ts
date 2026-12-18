import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { rememberArtifact, resetRememberedArtifacts } from './artifactBodies';
import { DESKTOP_ONLY, FIGURE_GONE, loadContent } from './loadContent';

const readArtifactFile = vi.fn();
const prepareArtifactHtml = vi.fn();
const list = vi.fn();
const original = window.electron;

function desktop(extra: Record<string, unknown> = { panelFiles: { list } }) {
  window.electron = {
    readArtifactFile,
    prepareArtifactHtml,
    ...extra,
  } as unknown as typeof window.electron;
}

beforeEach(() => {
  readArtifactFile.mockReset();
  prepareArtifactHtml.mockReset();
  list.mockReset().mockResolvedValue({ found: false });
  resetRememberedArtifacts();
  desktop();
});
afterEach(() => {
  window.electron = original;
});

const load = (path: string, html?: 'prepared' | 'raw') =>
  loadContent({ kind: 'file', path }, { index: null, html });

describe('loadContent', () => {
  it('reads a folder by its first level, never by its whole tree', async () => {
    list.mockResolvedValue({
      found: true,
      path: '/w/results',
      truncated: false,
      branch: 'main',
      entries: [{ name: 'a.csv', path: '/w/results/a.csv', isDirectory: false, size: 4 }],
    });
    const state = await load('/w/results');
    expect(readArtifactFile).not.toHaveBeenCalled();
    expect(state).toMatchObject({
      kind: 'file',
      preview: {
        kind: 'directory',
        title: 'results',
        path: '/w/results',
        entries: [{ name: 'a.csv', relativePath: 'a.csv', parentPath: '', size: 4 }],
        found: true,
      },
    });
  });

  it('reads a file with no extension as a file, and never lists one that has one', async () => {
    const file = { kind: 'text', text: 'all:', path: '/w/Makefile', found: true };
    readArtifactFile.mockResolvedValue(file);
    expect(await load('/w/Makefile')).toEqual({ kind: 'file', preview: file });
    expect(list).toHaveBeenCalledWith('/w/Makefile');
    list.mockClear();
    await load('/w/fit.R');
    expect(list).not.toHaveBeenCalled();
  });

  it('keeps a page’s source beside the prepared one, and says when it could not prepare it', async () => {
    readArtifactFile.mockResolvedValue({ kind: 'html', text: '<p>a</p>', found: true });
    prepareArtifactHtml.mockResolvedValue({ html: '<p>prepared</p>' });
    expect(await load('/w/a.html')).toMatchObject({
      preview: { text: '<p>a</p>', preparedHtml: '<p>prepared</p>' },
    });
    expect(await load('/w/a.html', 'raw')).toEqual({
      kind: 'file',
      preview: { kind: 'html', text: '<p>a</p>', found: true },
    });
    prepareArtifactHtml.mockRejectedValue(new Error('no'));
    expect(await load('/w/a.html')).toEqual({
      kind: 'file',
      preview: { kind: 'html', text: '<p>a</p>', found: true },
    });
  });

  it('says that a folder needs the desktop app in a browser, and leaves a missing file as it is', async () => {
    const refused = { kind: 'error', title: 'x', path: '/w/x', error: 'no', found: false };
    readArtifactFile.mockResolvedValue(refused);
    const listFiles = vi.fn().mockResolvedValue(['a.csv']);
    desktop({ listFiles, listSkillDirs: vi.fn().mockResolvedValue([]) });
    expect(await load('/w/x')).toEqual({ kind: 'error', message: DESKTOP_ONLY });
    listFiles.mockResolvedValue([]);
    expect(await load('/w/x')).toEqual({ kind: 'file', preview: refused });
  });

  it('finds an artifact by its key, and says when the chat no longer has it', async () => {
    const place = { kind: 'artifact' as const, key: 'fig:umap' };
    expect(await loadContent(place, { index: null })).toEqual({
      kind: 'error',
      message: FIGURE_GONE,
    });
    rememberArtifact({ kind: 'html', key: 'fig:umap', title: 'UMAP', html: '<svg/>' });
    prepareArtifactHtml.mockRejectedValue(new Error('no'));
    expect(await loadContent(place, { index: null })).toEqual({ kind: 'html', html: '<svg/>' });
    prepareArtifactHtml.mockResolvedValue({ html: 'ready' });
    expect(await loadContent(place, { index: null })).toEqual({ kind: 'html', html: 'ready' });
  });
});
