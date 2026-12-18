import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanup, render, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { inlineArtifactCdnAssets } from '../../utils/artifactCdnAssets';
import { LIBRARY_UNAVAILABLE_REASON } from './frameMessages';
import { ArtifactViewer } from './panel/panelTestKit';

/**
 * A missing bundled library should produce a readable, local error without
 * asking the agent to spend another turn repairing a valid figure.
 */
const here = dirname(fileURLToPath(import.meta.url));
const FIGURE = '../../../../../crates/biorouter-mcp/src/autovisualiser/figure';
const read = (name: string) => readFileSync(resolve(here, FIGURE, name), 'utf-8');
/** The runtime every figure carries, less its look layer: the style, the core and the page side. */
const RUNTIME = [
  `window.__BR_VIZ_HOST_THEME__='light';window.__BR_VIZ_STYLE__=${read('figure-style.json')};`,
  read('figure-core.mjs').replace('export const figureCore', 'const figureCore'),
  read('figure.js'),
].join('\n');
const D3 = 'https://cdn.jsdelivr.net/npm/d3@7.9.0/dist/d3.min.js';
const PLAIN_LINE =
  'A local chart library is unavailable. Reopen the figure in an updated Biorouter app.';

type RenderErrorMessage = {
  type: 'biorouter-viz-render-error';
  payload: { message: string; detail: string; reason?: string };
};

/**
 * Run a figure through the real rewriter and the real shared runtime: its
 * library tag goes through `inlineArtifactCdnAssets` with a missing bundle,
 * then each script runs, in order, in a frame of its own (jsdom has no
 * `srcdoc`, so they are appended one by one). Returns the frame's document and
 * whatever the figure posted to the panel.
 */
async function runFigure(draw: string, loadFails: boolean) {
  const figure =
    `<head><script src="${D3}"></script><script>${RUNTIME}</script></head>` +
    `<body><script>${draw}</script></body>`;
  const html = await inlineArtifactCdnAssets(figure, async () => {
    if (loadFails) throw new TypeError('missing bundle');
    return 'window.d3 = { select: function () { return null; } };';
  });

  const frame = document.createElement('iframe');
  document.body.appendChild(frame);
  const doc = frame.contentDocument as Document;
  doc.body.innerHTML = '<div class="viz-root"></div>';

  // The window the figure posts to. Not the test's `window`: vitest copies the
  // jsdom window's properties onto Node's global, while the frame's parent is
  // the jsdom window itself.
  const panel = (frame.contentWindow as Window).parent;
  const posted: unknown[] = [];
  const postMessage = vi.spyOn(panel, 'postMessage').mockImplementation((data: unknown) => {
    posted.push(data);
  });
  try {
    for (const [, source] of html.matchAll(/<script>([\s\S]*?)<\/script>/g)) {
      const script = doc.createElement('script');
      script.textContent = source;
      doc.head.appendChild(script);
    }
  } finally {
    postMessage.mockRestore();
  }
  const renderErrors = posted.filter(
    (data): data is RenderErrorMessage =>
      (data as { type?: string } | null)?.type === 'biorouter-viz-render-error'
  );
  return { doc, renderErrors };
}

function installElectron() {
  Object.defineProperty(window, 'electron', {
    configurable: true,
    writable: true,
    value: {
      prepareArtifactHtml: vi.fn(async ({ html }: { html: string }) => ({ html })),
      readArtifactFile: vi.fn(),
      openDirectoryInExplorer: vi.fn(),
      openExternal: vi.fn(),
      openArtifactInBrowser: vi.fn(),
      platform: 'darwin',
    },
  });
}

async function mountFigurePanel(onRenderError: () => void) {
  installElectron();
  const { container } = render(
    <ThemeProvider>
      <ArtifactViewer
        artifact={{
          kind: 'html',
          title: 'Sankey Diagram',
          html: '<!doctype html><html><body><div class="viz-root"></div></body></html>',
        }}
        onClose={vi.fn()}
        onRenderError={onRenderError}
      />
    </ThemeProvider>
  );
  let frame: HTMLIFrameElement | null = null;
  await waitFor(() => {
    frame = container.querySelector('iframe');
    expect(frame).not.toBeNull();
  });
  return frame as unknown as HTMLIFrameElement;
}

/** Post `data` as the panel's own figure frame, the only sender it trusts. */
const postFromFigure = (frame: HTMLIFrameElement, data: unknown) =>
  window.dispatchEvent(new MessageEvent('message', { source: frame.contentWindow, data }));

beforeEach(() => {
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }),
  });
});

afterEach(() => {
  cleanup();
  document.querySelectorAll('body > iframe').forEach((frame) => frame.remove());
});

describe('a figure whose library could not be loaded', () => {
  it('the_figure_names_a_missing_library_plainly', async () => {
    const { doc, renderErrors } = await runFigure(
      "BioRouterViz.guard(function () { d3.select('.viz-root'); });",
      true
    );

    const card = doc.querySelector('[role="alert"]') as HTMLElement;
    expect(card).not.toBeNull();
    // One plain line, and nothing of the ReferenceError behind it.
    expect(card.textContent).toBe(PLAIN_LINE);
    expect(card.textContent).not.toContain('not defined');
    // The figure's own quiet note, which its stylesheet paints in the theme's ink, not a red card.
    expect(card.className).toBe('fig-note');
    expect(card.getAttribute('style')).toBeNull();

    expect(renderErrors).toHaveLength(1);
    expect(renderErrors[0].payload.message).toBe(PLAIN_LINE);
    expect(renderErrors[0].payload.reason).toBe(LIBRARY_UNAVAILABLE_REASON);
    expect(renderErrors[0].payload.detail).toContain('d3');
  });

  it('an ordinary failure still reports its own error, with no library reason', async () => {
    const { doc, renderErrors } = await runFigure(
      "BioRouterViz.guard(function () { throw new Error('bad data point'); });",
      false
    );

    const card = doc.querySelector('[role="alert"]') as HTMLElement;
    expect(card.textContent).toContain('This figure could not be drawn.');
    expect(card.textContent).toContain('bad data point');
    expect(renderErrors).toHaveLength(1);
    expect(renderErrors[0].payload.reason).toBeUndefined();
    expect(renderErrors[0].payload.detail).toContain('bad data point');
  });

  it('a_library_unavailable_error_does_not_start_a_repair_turn', async () => {
    const { renderErrors } = await runFigure(
      "BioRouterViz.guard(function () { d3.select('.viz-root'); });",
      true
    );
    expect(renderErrors).toHaveLength(1);
    expect(renderErrors[0].payload.reason).toBe(LIBRARY_UNAVAILABLE_REASON);
    const onRenderError = vi.fn();
    const frame = await mountFigurePanel(onRenderError);

    // The message exactly as the figure's runtime posted it.
    postFromFigure(frame, renderErrors[0]);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(onRenderError).not.toHaveBeenCalled();

    // An ordinary render error from the same frame still asks for a repair.
    postFromFigure(frame, {
      type: 'biorouter-viz-render-error',
      payload: {
        message: 'This visualization could not be rendered.',
        detail: "TypeError: Cannot read properties of undefined (reading 'value')",
      },
    });
    expect(onRenderError).toHaveBeenCalledTimes(1);
    expect(onRenderError).toHaveBeenCalledWith(
      expect.objectContaining({
        artifactTitle: 'Sankey Diagram',
        detail: "TypeError: Cannot read properties of undefined (reading 'value')",
      })
    );
  });
});
