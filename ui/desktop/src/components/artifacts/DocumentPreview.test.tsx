import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ThemeProvider } from '../../contexts/ThemeContext';
import { GENERATED_THEMES, THEME_FAMILY_IDS } from '../../styles/themes.generated';
import userEvent from '@testing-library/user-event';
import DocumentPreview, {
  drawsWhole,
  fitWordPages,
  prepareSpreadsheetHtml,
} from './DocumentPreview';
import { PREVIEW_COPY } from './copy';
import { pdfPageLocator } from './pdfLocator';
import type { ArtifactDocumentFormat, ArtifactFilePreview } from './artifactTypes';
import { panelStore } from './panel/panelStore';
import { VIEWER_COPY } from './viewers/viewerCopy';
import { installViewerElectron, resetViewersForTests, showFile } from './viewers/viewerTestKit';

const renderDocx = vi.fn(async (_data: ArrayBuffer, container: HTMLElement) => {
  const wrapper = document.createElement('div');
  wrapper.className = 'docx-wrapper';
  const page = document.createElement('section');
  page.className = 'docx';
  page.textContent = 'Genome report';
  page.getBoundingClientRect = vi.fn(() => ({
    bottom: 800,
    height: 800,
    left: 0,
    right: 640,
    top: 0,
    width: 640,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  }));
  wrapper.append(page);
  container.append(wrapper);
});
const cancelPdfRender = vi.fn();
const renderPdfPage = vi.fn(() => ({ promise: Promise.resolve(), cancel: cancelPdfRender }));
const cleanupPdfPage = vi.fn();
const getPdfText = vi.fn(async (_pageNumber: number) => ({ items: [], styles: {}, lang: null }));
const getPdfPage = vi.fn(async (pageNumber: number) => ({
  getViewport: ({ scale }: { scale: number }) => ({
    width: 612 * scale,
    height: 792 * scale,
    scale,
    userUnit: 1,
  }),
  render: renderPdfPage,
  cleanup: cleanupPdfPage,
  getTextContent: () => getPdfText(pageNumber),
}));
// pdf.js's text layer, standing in for the real one (pdfTextLayer.browser.test.tsx
// lays out real text). It writes one span per page so a test can see a layer
// built and freed.
const cancelTextLayer = vi.fn();
const updateTextLayer = vi.fn((_next: { viewport: { scale: number } }) => undefined);
const textLayers: Array<{ container: HTMLElement; viewport: { scale: number } }> = [];
class StubTextLayer {
  static cleanup = vi.fn();
  constructor(readonly options: { container: HTMLElement; viewport: { scale: number } }) {
    textLayers.push(options);
  }
  render() {
    const span = document.createElement('span');
    span.textContent = 'Page text';
    this.options.container.append(span);
    return Promise.resolve();
  }
  update(next: { viewport: { scale: number } }) {
    updateTextLayer(next);
  }
  cancel() {
    cancelTextLayer();
  }
}
const destroyPdf = vi.fn(async () => undefined);
// Typed parameter, not `()`, so the asset-configuration test can read
// `mock.calls[0][0]` — with no declared argument the tuple is empty and
// inspecting the options object is a type error.
const getPdfDocument = vi.fn((_options: Record<string, unknown>) => ({
  promise: Promise.resolve({ numPages: 2, getPage: getPdfPage, destroy: destroyPdf }),
  destroy: destroyPdf,
}));
const renderWorkbook = vi.fn(async () => [
  '<html><head></head><body><script>window.bad = true</script><table><tr><td style="color: rgba(255,255,255,0); background-color: rgba(23,59,87,0)">Gene</td></tr></table></body></html>',
]);
const destroyPresentation = vi.fn();
// The options parameter is declared so the centring test can read
// `mock.calls[0][2].scrollContainer`; without it the tuple has two entries.
const renderPresentation = vi.fn(
  async (
    _data: ArrayBuffer,
    container: HTMLElement,
    _options: { scrollContainer?: HTMLElement | null }
  ) => {
    container.textContent = 'PowerPoint slide';
    return { destroy: destroyPresentation };
  }
);

vi.mock('docx-preview', () => ({ renderAsync: renderDocx }));
// The non-legacy entry point, and `workerPort` rather than `workerSrc` — both
// deliberate. jsdom has no Worker, so the component's `new Worker(...)` is
// stubbed in the setup below.
vi.mock('pdfjs-dist/legacy/build/pdf.mjs', () => ({
  getDocument: getPdfDocument,
  GlobalWorkerOptions: { workerPort: null },
  TextLayer: StubTextLayer,
}));
vi.mock('xlsx-preview', () => ({ xlsx2Html: renderWorkbook }));
const readSheetNames = vi.fn(async (): Promise<string[] | null> => null);
vi.mock('./xlsxSheetNames', () => ({ xlsxSheetNames: () => readSheetNames() }));
vi.mock('@aiden0z/pptx-renderer', () => ({
  PptxViewer: { open: renderPresentation },
  RECOMMENDED_ZIP_LIMITS: {},
}));

// jsdom implements no Worker. `PdfPreview` constructs one for pdf.js's
// `workerPort`, so without this every PDF test throws before it renders.
class StubWorker {
  terminate() {}
  postMessage() {}
  addEventListener() {}
  removeEventListener() {}
}
vi.stubGlobal('Worker', StubWorker);

function documentFile(format: ArtifactDocumentFormat) {
  return {
    kind: 'document',
    format,
    title: `preview.${format}`,
    path: `/work/preview.${format}`,
    mimeType:
      format === 'pdf' ? 'application/pdf' : 'application/vnd.openxmlformats-officedocument',
    data: new Uint8Array([1, 2, 3]).buffer,
    size: 3,
    found: true,
  } satisfies Extract<ArtifactFilePreview, { kind: 'document' }>;
}

describe('DocumentPreview', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    textLayers.length = 0;
    vi.stubGlobal('IntersectionObserver', undefined);
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(
          private readonly callback: (
            entries: Array<{ contentRect: { width: number } }>,
            observer: unknown
          ) => void
        ) {}

        observe() {
          this.callback([{ contentRect: { width: 480 } }], this);
        }

        disconnect() {}
        unobserve() {}
      }
    );
  });

  // The type of a page drawn to a narrow panel is too small to read (measured in a real browser by
  // viewers/documentSelection.browser.test.tsx).
  it.each(['pdf', 'docx', 'pptx'] as const)(
    'zooms a %s from the items every page has in the ⋯ menu, and keeps its zoom',
    async (format) => {
      installViewerElectron();
      resetViewersForTests();
      const shown = showFile(documentFile(format));
      const items = [PREVIEW_COPY.zoomOut, VIEWER_COPY.fitWidth(100), PREVIEW_COPY.zoomIn];
      await waitFor(() => expect(shown.more().slice(-3)).toEqual(items));
      await act(async () => shown.item(PREVIEW_COPY.zoomIn).run());
      const pill = await screen.findByRole('group', { name: PREVIEW_COPY.zoomControls });
      expect(pill).toHaveTextContent('125%');
      shown.unmount();

      const again = showFile(documentFile(format));
      expect(await screen.findByRole('group', { name: PREVIEW_COPY.zoomControls })).toBeVisible();
      await act(async () => again.item(VIEWER_COPY.fitWidth(125)).run());
      expect(screen.queryByRole('group', { name: PREVIEW_COPY.zoomControls })).toBeNull();
      Reflect.deleteProperty(window, 'electron');
    }
  );

  it('renders PDF pages without the embedded Chromium controls', async () => {
    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);

    const preview = await screen.findByLabelText('preview.pdf PDF preview');
    expect(preview.tagName).toBe('DIV');
    expect(screen.queryByRole('iframe')).toBeNull();
    expect(await screen.findByLabelText('Page 1 of 2')).toBeVisible();
    expect(screen.getByLabelText('Page 2 of 2')).toBeVisible();
    await waitFor(() => {
      expect(document.querySelectorAll('canvas[data-rendered="true"]')).toHaveLength(2);
    });
    expect([...new Set(getPdfPage.mock.calls.map(([number]) => number))]).toEqual([1, 2]);
  });

  it('releases a PDF page canvas backing store after the page leaves the viewport margin', async () => {
    const intersectionCallbacks: Array<(entries: Array<{ isIntersecting: boolean }>) => void> = [];
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(callback: (entries: Array<{ isIntersecting: boolean }>) => void) {
          intersectionCallbacks.push(callback);
        }

        observe() {}
        disconnect() {}
        unobserve() {}
      }
    );

    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);

    await screen.findByLabelText('preview.pdf PDF preview');
    await waitFor(() => expect(intersectionCallbacks).toHaveLength(2));
    const firstCanvas = screen.getByLabelText('Page 1 of 2').querySelector('canvas');
    expect(firstCanvas).not.toBeNull();
    await waitFor(() => expect(firstCanvas).toHaveProperty('width', 0));

    act(() => intersectionCallbacks[0]([{ isIntersecting: true }]));
    await waitFor(() => expect(firstCanvas!.width).toBeGreaterThan(0));
    await waitFor(() => expect(firstCanvas).toHaveAttribute('data-rendered', 'true'));

    act(() => intersectionCallbacks[0]([{ isIntersecting: false }]));
    await waitFor(() => expect(firstCanvas).toHaveProperty('width', 0));
    expect(firstCanvas).toHaveProperty('height', 0);
    expect(cleanupPdfPage).toHaveBeenCalled();
  });

  // panel.md 22: each page's text is laid over its canvas, built and freed with
  // the canvas, so a drag can select it. The layout itself is pdf.js's, measured
  // in a real browser by pdfTextLayer.browser.test.tsx.
  it('lays each drawn page’s text over its canvas and frees it with the canvas', async () => {
    const intersectionCallbacks: Array<(entries: Array<{ isIntersecting: boolean }>) => void> = [];
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(callback: (entries: Array<{ isIntersecting: boolean }>) => void) {
          intersectionCallbacks.push(callback);
        }

        observe() {}
        disconnect() {}
        unobserve() {}
      }
    );

    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);
    await screen.findByLabelText('preview.pdf PDF preview');
    await waitFor(() => expect(intersectionCallbacks).toHaveLength(2));
    const firstPage = screen.getByLabelText('Page 1 of 2');
    expect(firstPage).toHaveAttribute('data-pdf-page', '1');
    const layer = firstPage.querySelector<HTMLElement>('.br-pdf-page > .textLayer');
    expect(layer).not.toBeNull();
    // Over the canvas, in the same box.
    expect(layer!.previousElementSibling?.tagName).toBe('CANVAS');
    expect(layer).toBeEmptyDOMElement();

    act(() => intersectionCallbacks[0]([{ isIntersecting: true }]));
    await waitFor(() => expect(layer).toHaveTextContent('Page text'));
    expect(textLayers[textLayers.length - 1]?.container).toBe(layer);
    // pdf.js sizes the layer from the page's scale: 480px for a 612pt page.
    expect(
      firstPage
        .querySelector<HTMLElement>('.br-pdf-page')!
        .style.getPropertyValue('--total-scale-factor')
    ).toBe(String(480 / 612));
    // The end marker pdf.js's selection helper moves (preview-panel.css).
    expect(layer!.querySelector('.endOfContent')).not.toBeNull();
    expect(getPdfText).toHaveBeenCalledWith(1);

    act(() => intersectionCallbacks[0]([{ isIntersecting: false }]));
    await waitFor(() => expect(layer).toBeEmptyDOMElement());
    expect(cancelTextLayer).toHaveBeenCalled();
    // The second page was never near the view: no layer was built for it.
    expect(screen.getByLabelText('Page 2 of 2').querySelector('.textLayer')).toBeEmptyDOMElement();
    expect(getPdfText).not.toHaveBeenCalledWith(2);
  });

  // A freed page's text leaves the document, and a range over it goes on without
  // it and says nothing. A selection keeps the words of the pages it covers.
  it('keeps the text a selection covers, drawn or not, and frees the pictures', async () => {
    getPdfDocument.mockReturnValueOnce({
      promise: Promise.resolve({ numPages: 5, getPage: getPdfPage, destroy: destroyPdf }),
      destroy: destroyPdf,
    });
    const near: Array<(entries: Array<{ isIntersecting: boolean }>) => void> = [];
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(callback: (entries: Array<{ isIntersecting: boolean }>) => void) {
          near.push(callback);
        }

        observe() {}
        disconnect() {}
        unobserve() {}
      }
    );
    const announced = vi.fn();
    const onSelectionChange = (event: Event) => void (event.isTrusted || announced());
    document.addEventListener('selectionchange', onSelectionChange);
    const selection = document.getSelection()!;
    try {
      render(
        <DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />
      );
      await screen.findByLabelText('preview.pdf PDF preview');
      await waitFor(() => expect(near).toHaveLength(5));
      const page = (number: number) => screen.getByLabelText(`Page ${number} of 5`);
      const layer = (number: number) => page(number).querySelector<HTMLElement>('.textLayer')!;
      const words = (number: number) => layer(number).querySelector('span')!.firstChild!;
      const picture = (number: number) => page(number).querySelector('canvas')!.width;

      // A caret on page 1, as a click leaves; then the view moves on to page 4.
      act(() => near[0]([{ isIntersecting: true }]));
      await waitFor(() => expect(layer(1)).toHaveTextContent('Page text'));
      await act(async () => selection.collapse(words(1), 5));
      act(() => near[0]([{ isIntersecting: false }]));
      act(() => near[3]([{ isIntersecting: true }]));
      await waitFor(() => expect(layer(4)).toHaveTextContent('Page text'));
      expect(picture(1)).toBe(0);
      expect(layer(1)).toHaveTextContent('Page text');

      // Shift-click there. Pages 2 and 3 were never near the view.
      expect(layer(2)).toBeEmptyDOMElement();
      await act(async () => selection.setBaseAndExtent(words(1), 5, words(4), 4));
      await waitFor(() => expect(layer(3)).toHaveTextContent('Page text'));
      expect(layer(2)).toHaveTextContent('Page text');
      expect(picture(2)).toBe(0);
      expect(layer(5)).toBeEmptyDOMElement();
      expect(pdfPageLocator(page(1).parentElement)).toBe(', pages 1 to 4');
      // Neither end moved when their words arrived, so the page says it once:
      // the menu offers the text it read last.
      await waitFor(() => expect(announced).toHaveBeenCalledTimes(1));

      await act(async () => selection.removeAllRanges());
      await waitFor(() => expect(layer(2)).toBeEmptyDOMElement());
      expect(layer(1)).toBeEmptyDOMElement();
      expect(layer(4)).toHaveTextContent('Page text');
    } finally {
      document.removeEventListener('selectionchange', onSelectionChange);
      selection.removeAllRanges();
    }
  });

  it('scales the same text when the panel is resized, so a selection survives', async () => {
    const resize: Array<(width: number) => void> = [];
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(
          private readonly callback: (entries: Array<{ contentRect: { width: number } }>) => void
        ) {}

        observe() {
          const measure = (width: number) => this.callback([{ contentRect: { width } }]);
          resize.push(measure);
          // The preview can be visible before a page subscribes to its initial measurement.
          measure(480);
        }

        disconnect() {}
        unobserve() {}
      }
    );
    // Reproduce the region becoming visible before the pages have registered for resize.
    const RegularObserver = ResizeObserver;
    const registrations: Array<() => void> = [];
    let deferred = true;
    vi.stubGlobal(
      'ResizeObserver',
      class extends RegularObserver {
        override observe(target: Element) {
          if (deferred) registrations.push(() => super.observe(target));
          else super.observe(target);
        }
      }
    );
    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);
    await screen.findByLabelText('preview.pdf PDF preview');
    const page = screen.getByLabelText('Page 1 of 2');
    act(() => {
      deferred = false;
      registrations.forEach((register) => register());
    });
    await waitFor(() => expect(page.querySelector('.textLayer')).toHaveTextContent('Page text'));
    const span = page.querySelector('.textLayer span');
    const built = textLayers.length;

    act(() => resize.forEach((to) => to(306)));
    expect(page.querySelector('.textLayer span')).toBe(span);
    expect(textLayers).toHaveLength(built);
    expect(updateTextLayer.mock.calls[0][0].viewport.scale).toBe(0.5);
    expect(
      page
        .querySelector<HTMLElement>('.br-pdf-page')!
        .style.getPropertyValue('--total-scale-factor')
    ).toBe('0.5');
    // The picture is drawn again at the new size.
    await waitFor(() => expect(page.querySelector('canvas')!.style.width).toBe('306px'));
  });

  it('names the page or pages a selection is on, for the quote’s locator', () => {
    const root = document.createElement('div');
    root.innerHTML =
      '<figure data-pdf-page="3"><div class="textLayer"><span>alpha beta</span></div></figure>' +
      '<figure data-pdf-page="4"><div class="textLayer"><span>gamma</span></div></figure>';
    document.body.append(root);
    const [three, four] = Array.from(root.querySelectorAll('span'));
    const selection = document.getSelection()!;
    try {
      expect(pdfPageLocator(root)).toBe('');
      selection.setBaseAndExtent(three.firstChild!, 0, three.firstChild!, 5);
      expect(pdfPageLocator(root)).toBe(', page 3');
      selection.setBaseAndExtent(three.firstChild!, 6, four.firstChild!, 2);
      expect(pdfPageLocator(root)).toBe(', pages 3 to 4');
      // A selection outside the preview names no page.
      expect(pdfPageLocator(document.createElement('div'))).toBe('');
    } finally {
      selection.removeAllRanges();
      root.remove();
    }
  });

  // The regression this guards is not cosmetic and does not announce itself.
  // pdf.js 6 loads its JPEG 2000 and JBIG2 decoders from `wasmUrl`; without it
  // a scanned or medical PDF renders with its images silently missing — no
  // error, no placeholder. The panel shipped that way. `cMapUrl` is the same
  // shape of failure for CJK glyphs.
  it('gives pdf.js its offline decoders, cmaps, fonts and colour profiles', async () => {
    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);
    await screen.findByLabelText('preview.pdf PDF preview');

    expect(getPdfDocument).toHaveBeenCalledTimes(1);
    const options = getPdfDocument.mock.calls[0][0];

    for (const key of ['wasmUrl', 'cMapUrl', 'standardFontDataUrl', 'iccUrl']) {
      const value = options[key];
      expect(value, `${key} must be configured`).toEqual(expect.any(String));
      // pdf.js throws "Invalid factory url … must include trailing slash"
      // rather than degrading, so this is a hard failure at load, not a nicety.
      expect(String(value).endsWith('/'), `${key} must end in a trailing slash`).toBe(true);
    }
    expect(options.cMapPacked).toBe(true);
  });

  // pdf.js defaults `maxImageSize` to -1, meaning unlimited, and the page-level
  // cap cannot substitute: it reads the viewport, which comes from the declared
  // MediaBox. A 612x792 page carrying one `/Width 30000 /Height 30000` image
  // clears that cap and still asks the worker for ~3.6 GB.
  it('bounds the pixels pdf.js will decode for a single embedded image', async () => {
    render(<DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />);
    await screen.findByLabelText('preview.pdf PDF preview');

    const { maxImageSize } = getPdfDocument.mock.calls[0][0];
    expect(maxImageSize).toEqual(expect.any(Number));
    expect(maxImageSize).toBeGreaterThan(0);
    // Above a 600 DPI full-page scan (~35 MP), which this panel has to render,
    // and far below the gigapixel decode the cap exists to refuse.
    expect(maxImageSize).toBeGreaterThanOrEqual(35_000_000);
    expect(maxImageSize).toBeLessThanOrEqual(100_000_000);
  });

  it('fits Word pages to the same fractional width on resize, zoom and reset', async () => {
    const container = document.createElement('div');
    container.style.width = '360.5px';
    Object.defineProperty(container, 'clientWidth', { value: 361 });
    await renderDocx(new ArrayBuffer(0), container);
    const page = container.querySelector<HTMLElement>('section.docx')!;
    const fittedWidth = () => Number(page.dataset.previewScale) * 640;

    fitWordPages(container, 360.5);
    expect(fittedWidth()).toBe(336.5);
    fitWordPages(container, undefined, 200);
    expect(fittedWidth()).toBe(673);
    fitWordPages(container);
    expect(fittedWidth()).toBe(336.5);
  });

  it('renders Word documents as pages fitted to the preview width', async () => {
    render(
      <DocumentPreview file={documentFile('docx')} resolvedTheme="light" isResizing={false} />
    );

    const page = await screen.findByText('Genome report');
    expect(page).toBeInTheDocument();
    await waitFor(() => expect(page).toHaveAttribute('data-preview-scale', '0.7125'));
    expect(renderDocx).toHaveBeenCalledOnce();
  });

  it('draws a sheet in the frame every figure has, with nothing of the workbook’s that runs', async () => {
    render(<DocumentPreview file={documentFile('xlsx')} resolvedTheme="dark" isResizing={false} />);

    const frame = await screen.findByLabelText('preview.xlsx, Sheet 1');
    await waitFor(() => expect(frame.getAttribute('srcdoc')).toContain('Gene'));
    const srcdoc = frame.getAttribute('srcdoc') ?? '';
    expect(srcdoc).not.toContain('window.bad');
    expect(srcdoc).toContain('color: rgb(255, 255, 255)');
    expect(srcdoc).toContain('background-color: rgb(23, 59, 87)');
    // Biorouter's own reporters are the only script, and the policy lets no other run: they are what
    // lets its text be selected.
    const nonce = /script-src 'nonce-([0-9a-f]{32})'/.exec(srcdoc)?.[1];
    expect(srcdoc.match(/<script[^>]*>/g)).toEqual([
      `<script nonce="${nonce}">`,
      `<script nonce="${nonce}">`,
    ]);
    expect(srcdoc).not.toMatch(/script-src[^;"]*unsafe/);
    // No origin and no popup. `allow-downloads` is what the one frame has for every figure.
    const sandbox = frame.getAttribute('sandbox')?.split(/\s+/) ?? [];
    expect(sandbox).toContain('allow-scripts');
    for (const open of ['allow-same-origin', 'allow-popups', 'allow-forms', 'allow-top-navigation'])
      expect(sandbox).not.toContain(open);
  });

  /**
   * The sheets are picked beside the sheet (panel.md 8.2), by the names the workbook gives them,
   * not from the bar or a "Sheet 1 / Sheet 2" strip. The fidelity sentence is an InfoTip there too.
   */
  it('picks a sheet by its name over the corner of the sheet, with the fidelity note as help', async () => {
    renderWorkbook.mockResolvedValueOnce([
      '<html><head></head><body><table><tr><td>Counts sheet</td></tr></table></body></html>',
      '<html><head></head><body><table><tr><td>Notes sheet</td></tr></table></body></html>',
    ]);
    readSheetNames.mockResolvedValueOnce(['Counts', 'Q&A notes']);
    render(
      <DocumentPreview file={documentFile('xlsx')} resolvedTheme="light" isResizing={false} />
    );

    const picker = await screen.findByTestId('artifact-sheet-picker');
    expect(picker).toHaveTextContent('Counts');
    expect(picker.closest('.br-content-corner')).not.toBeNull();
    expect(screen.getByTestId('document-fidelity-note')).toHaveAccessibleDescription(
      /formulas show their last computed value/
    );

    await userEvent.click(picker);
    await userEvent.click(await screen.findByRole('menuitemradio', { name: 'Q&A notes' }));
    const frame = await screen.findByLabelText('preview.xlsx, Q&A notes');
    await waitFor(() => expect(frame.getAttribute('srcdoc')).toContain('Notes sheet'));
    // Converted once: another sheet is drawn from what was read.
    expect(renderWorkbook).toHaveBeenCalledOnce();
  });

  it('revokes workbook blob URLs discovered after the preview unmounts', async () => {
    let resolveWorkbook!: (sheets: string[]) => void;
    renderWorkbook.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveWorkbook = resolve;
        })
    );
    const revokeObjectURL = vi.fn();
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      value: revokeObjectURL,
    });
    const view = render(
      <DocumentPreview file={documentFile('xlsx')} resolvedTheme="light" isResizing={false} />
    );
    await waitFor(() => expect(renderWorkbook).toHaveBeenCalledOnce());

    view.unmount();
    resolveWorkbook([
      '<html><head></head><body><img src="blob:https://preview.test/late-unmount"></body></html>',
    ]);

    await waitFor(() =>
      expect(revokeObjectURL).toHaveBeenCalledWith('blob:https://preview.test/late-unmount')
    );
  });

  it('paints a new theme from the workbook it read, without reading it again', async () => {
    renderWorkbook.mockResolvedValueOnce([
      '<html><head></head><body><img src="blob:https://preview.test/picture">Gene</body></html>',
    ]);
    const revokeObjectURL = vi.fn();
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      value: revokeObjectURL,
    });
    const file = documentFile('xlsx');
    const view = render(<DocumentPreview file={file} resolvedTheme="light" isResizing={false} />);
    const srcdoc = () => screen.getByLabelText('preview.xlsx, Sheet 1').getAttribute('srcdoc');
    await screen.findByLabelText('preview.xlsx, Sheet 1');
    await waitFor(() => expect(srcdoc()).toContain('color-scheme: light'));

    view.rerender(<DocumentPreview file={file} resolvedTheme="dark" isResizing={false} />);
    await waitFor(() => expect(srcdoc()).toContain('color-scheme: dark'));
    expect(renderWorkbook).toHaveBeenCalledOnce();
    // Its pictures are still the ones that were read, and go when the preview does.
    expect(srcdoc()).toContain('blob:https://preview.test/picture');
    expect(revokeObjectURL).not.toHaveBeenCalled();
    view.unmount();
    expect(revokeObjectURL).toHaveBeenCalledWith('blob:https://preview.test/picture');
  });

  it('renders PowerPoint slides and disposes the viewer on unmount', async () => {
    const view = render(
      <DocumentPreview file={documentFile('pptx')} resolvedTheme="light" isResizing={false} />
    );

    expect(await screen.findByText('PowerPoint slide')).toBeInTheDocument();
    expect(renderPresentation).toHaveBeenCalledOnce();
    await waitFor(() => {
      expect(document.querySelector('.artifact-pptx-preview')).toHaveAttribute(
        'data-rendered',
        'true'
      );
    });
    view.unmount();
    expect(destroyPresentation).toHaveBeenCalledOnce();
  });

  // The renderer sizes each slide from the width of the element it renders
  // into, read as `clientWidth`, which includes padding. When the gutter sat on
  // that element every slide was as wide as the whole panel: 12px from the left
  // edge and 12px past the right one, clipped, with 24px of sideways scroll.
  // jsdom has no layout, so this pins the structure that makes it impossible:
  // the measured element is unpadded and a separate parent scrolls.
  it('measures PowerPoint slides against an unpadded element inside a separate scroller', async () => {
    render(
      <DocumentPreview file={documentFile('pptx')} resolvedTheme="light" isResizing={false} />
    );
    await waitFor(() => expect(renderPresentation).toHaveBeenCalledOnce());

    const [, measured, options] = renderPresentation.mock.calls[0];
    expect(measured).toHaveClass('artifact-pptx-preview');
    const utilities = measured.className.split(/\s+/);
    expect(utilities.filter((name) => /^(p|px|pl|pr|ps|pe)-/.test(name))).toEqual([]);
    expect(utilities.filter((name) => name.startsWith('overflow-'))).toEqual([]);

    const scroller = options.scrollContainer;
    expect(scroller).not.toBe(measured);
    expect(scroller).toBe(measured.parentElement);
    expect(scroller).toHaveClass('artifact-pptx-scroll', 'artifact-document-scroll');
  });

  it('reserves the scrollbar gutter on both edges of every native-size document', async () => {
    const pdf = render(
      <DocumentPreview file={documentFile('pdf')} resolvedTheme="light" isResizing={false} />
    );
    expect(await screen.findByLabelText('preview.pdf PDF preview')).toHaveClass(
      'artifact-document-scroll'
    );
    pdf.unmount();

    const word = render(
      <DocumentPreview file={documentFile('docx')} resolvedTheme="light" isResizing={false} />
    );
    await screen.findByText('Genome report');
    expect(document.querySelector('.artifact-docx-preview')?.parentElement).toHaveClass(
      'artifact-document-scroll'
    );
    word.unmount();
  });
});

/**
 * The centring itself is asserted at the SOURCE, as `styles/composerFocus.test.ts`
 * does: jsdom has no layout engine, so no component test can measure the gap on
 * either side of a page. Measured in the real app when this landed: a PowerPoint
 * slide sat 12px from the left edge and -12px from the right, now 12/12; with a
 * classic scrollbar Word sat at 12/22 and PowerPoint at 12/-2, now 22/22 for both.
 */
describe('native-size document gutters (authored CSS)', () => {
  const css = readFileSync(join(__dirname, '../../styles/main.css'), 'utf8');
  const ruleBody = (selector: string) =>
    css.match(new RegExp(`(?:^|\\n)${selector.replace(/[.]/g, '\\.')}\\s*\\{([^}]*)\\}`))?.[1];

  it('mirrors a classic scrollbar onto the left edge of every document scroller', () => {
    expect(ruleBody('.artifact-document-scroll')).toMatch(/scrollbar-gutter:\s*stable both-edges;/);
  });

  it('puts the deck gutter on the scroller, never on the element the renderer measures', () => {
    expect(ruleBody('.artifact-pptx-scroll')).toMatch(/padding:\s*16px 12px;/);
    expect(css).not.toMatch(/\.artifact-pptx-preview[^{,]*\{[^}]*padding/);
  });
});

describe('workbook sheet theming', () => {
  afterEach(() => localStorage.clear());

  async function srcdocFor(family: string, resolvedTheme: 'light' | 'dark') {
    localStorage.setItem('theme_family', family);
    const view = render(
      <ThemeProvider>
        <DocumentPreview
          file={documentFile('xlsx')}
          resolvedTheme={resolvedTheme}
          isResizing={false}
        />
      </ThemeProvider>
    );
    const frame = await screen.findByLabelText('preview.xlsx, Sheet 1');
    await waitFor(() => expect(frame.getAttribute('srcdoc')).toContain('Gene'));
    const srcdoc = frame.getAttribute('srcdoc') ?? '';
    view.unmount();
    return srcdoc;
  }

  // The sheet document is sandboxed under `default-src 'none'`, so it cannot
  // load the app stylesheet and must inline literal colours. They used to be a
  // single hardcoded light/dark pair, which pinned every family to Parchment.
  it.each(THEME_FAMILY_IDS)('paints the %s ground, ink and table fill', async (family) => {
    for (const mode of ['light', 'dark'] as const) {
      const { background, foreground, card, fill, selection } =
        GENERATED_THEMES[family][mode].surface;
      const srcdoc = await srcdocFor(family, mode);
      expect(srcdoc).toContain(`color: ${foreground}`);
      expect(srcdoc).toContain(`background: ${background}`);
      expect(srcdoc).toContain(`table { background: ${card}; }`);
      expect(srcdoc).toContain(`background: ${fill};`);
      expect(srcdoc).toContain(`::selection { background: ${selection}; }`);
      expect(srcdoc).toContain(
        family === 'alma-mater'
          ? 'font-family: "Helvetica Neue", Helvetica, Arial, Arimo, "Liberation Sans", sans-serif'
          : 'font-family: "Schibsted Grotesk", "Helvetica Neue", Arial, sans-serif'
      );
    }
  });

  // The renderer's own stylesheet paints the row and column labels light blue and
  // the grid #f0f0f0 in every theme; the sheet puts them on the family's scales.
  it.each(THEME_FAMILY_IDS)(
    'puts the %s labels and grid on the family hairline',
    async (family) => {
      for (const mode of ['light', 'dark'] as const) {
        const { border, muted } = GENERATED_THEMES[family][mode].surface;
        const srcdoc = await srcdocFor(family, mode);
        expect(srcdoc).toContain(`td { border-color: ${border}; }`);
        expect(srcdoc).toMatch(
          new RegExp(
            `td\\.order \\{[^}]*color: ${muted};[^}]*font-size: calc\\(12px \\* 1\\.07\\);`
          )
        );
      }
    }
  );

  // Without this, re-hardcoding a colour would leave every per-family
  // assertion above still passing for whichever family the hardcode matched.
  it('gives each family a distinct dark sheet', async () => {
    const rendered: string[] = [];
    for (const family of THEME_FAMILY_IDS) rendered.push(await srcdocFor(family, 'dark'));
    expect(new Set(rendered).size).toBe(THEME_FAMILY_IDS.length);
  });

  // Theming must not have loosened what makes this safe to render: nothing of the workbook's runs,
  // loads, links or submits, whatever the frame's policy says.
  it('strips the sheet of everything that runs or leaves it', () => {
    const html = prepareSpreadsheetHtml(
      '<html><head><meta http-equiv="refresh" content="0;url=https://x.test"><base href="https://x.test">' +
        '<link rel="stylesheet" href="https://x.test/a.css"><script>window.bad = 1</script></head>' +
        '<body onload="window.bad = 2"><a href="https://x.test" target="_blank">Gene</a>' +
        '<iframe srcdoc="<script>window.bad = 3</script>"></iframe><form action="https://x.test"><input></form>' +
        '<img src="https://x.test/p.png" onerror="window.bad = 4"><img src="data:image/png;base64,AA=="></body></html>',
      'dark',
      'alma-mater',
      1
    );
    const page = new DOMParser().parseFromString(html, 'text/html');
    // Its policy is the frame's to write, and there is one.
    expect(page.querySelector('meta[http-equiv]')).toBeNull();
    expect(html).not.toMatch(/<script|window\.bad|x\.test|<iframe|<form|<input|\son\w+=/i);
    expect(page.querySelector('a')?.textContent).toBe('Gene');
    expect([...page.images].map((image) => image.getAttribute('src'))).toEqual([
      null,
      'data:image/png;base64,AA==',
    ]);
  });
});

/** Where a document is, beside it (panel.md 8.2), and what its tab keeps of that (14.4). */
describe('a document in a tab', () => {
  const PAGE = 800;
  const scroller = () => document.querySelector<HTMLElement>('.artifact-document-scroll')!;

  /** jsdom has no layout: pages 800px tall, 16 apart, in a view 600px tall. */
  function layOut(pages: string) {
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (
      this: Element
    ) {
      const box = (top: number, height: number) =>
        ({ top, height, bottom: top + height, left: 0, right: 600, width: 600 }) as DOMRect;
      const at = [...document.querySelectorAll(pages)].indexOf(this);
      return at < 0 ? box(0, 600) : box(at * (PAGE + 16) - scroller().scrollTop, PAGE);
    });
  }
  const scrollTo = async (top: number) => {
    scroller().scrollTop = top;
    await act(async () => {
      scroller().dispatchEvent(new Event('scroll'));
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
  };
  const position = () => screen.getByTestId('document-position').textContent;

  beforeEach(() => {
    vi.clearAllMocks();
    resetViewersForTests();
    installViewerElectron();
    vi.stubGlobal('IntersectionObserver', undefined);
    getPdfDocument.mockReturnValue({
      promise: Promise.resolve({ numPages: 5, getPage: getPdfPage, destroy: destroyPdf }),
      destroy: destroyPdf,
    });
  });
  afterEach(() => vi.restoreAllMocks());

  it('has nothing in the bar but its menu: a selection copies', async () => {
    const shown = showFile(documentFile('pdf'));
    await screen.findByLabelText('Page 1 of 5');
    expect(shown.bar()?.view).toBeUndefined();
    expect(shown.bar()?.copy).toBeUndefined();
    expect(shown.more()).toContain('Copy path');
  });

  it('says which page is read, goes to one it is sent to, and keeps it', async () => {
    layOut('[data-pdf-page]');
    const file = documentFile('pdf');
    const shown = showFile(file);
    await screen.findByLabelText('Page 1 of 5');
    await waitFor(() => expect(position()).toBe('Page 1 of 5'));
    await scrollTo(816 * 2 + 100);
    expect(position()).toBe('Page 3 of 5');
    expect(panelStore.view(shown.entryId).page).toBe(3);

    shown.goTo({ page: 4 });
    await waitFor(() => expect(position()).toBe('Page 4 of 5'));
    expect(scroller().scrollTop).toBe(816 * 3 - 12);
    // A page the document does not have is its last one (context.md 4).
    shown.goTo({ page: 40 });
    await waitFor(() => expect(position()).toBe('Page 5 of 5'));
    expect(panelStore.view(shown.entryId).page).toBe(5);

    // The tab was left and comes back: the same page, and nothing moves it.
    shown.unmount();
    showFile(file);
    await waitFor(() => expect(position()).toBe('Page 5 of 5'));
  });

  it('opens on the sheet it is sent to, whatever its case, and keeps it', async () => {
    renderWorkbook.mockResolvedValue(
      ['Counts sheet', 'Notes sheet', 'Last sheet'].map(
        (text) => `<html><head></head><body><table><tr><td>${text}</td></tr></table></body></html>`
      )
    );
    readSheetNames.mockResolvedValue(['Counts', 'Q&A notes', 'Last']);
    const file = documentFile('xlsx');
    const shown = showFile(file);
    await screen.findByLabelText('preview.xlsx, Counts');
    // The chat can say which sheet is in front before anyone picked one.
    await waitFor(() => expect(panelStore.view(shown.entryId).sheet).toBe('Counts'));

    shown.goTo({ sheet: 'q&a NOTES' });
    await screen.findByLabelText('preview.xlsx, Q&A notes');
    await waitFor(() => expect(panelStore.view(shown.entryId).sheet).toBe('Q&A notes'));
    shown.goTo({ sheet: 'No such sheet' });
    await screen.findByLabelText('preview.xlsx, Last');
    // A page means nothing to a workbook.
    shown.goTo({ page: 2 });
    expect(screen.getByLabelText('preview.xlsx, Last')).toBeInTheDocument();

    shown.unmount();
    showFile(file);
    expect(await screen.findByLabelText('preview.xlsx, Last')).toBeInTheDocument();
    renderWorkbook.mockReset();
    readSheetNames.mockReset().mockResolvedValue(null);
  });
});

// A slide that is not drawn has no text, so a selection running over it would lose its words.
describe('a deck drawn whole', () => {
  const deck = (slides: number, padding = 0) => {
    const names = Array.from({ length: slides }, (_, i) => `ppt/slides/slide${i + 1}.xml`);
    // Each part is named twice in a zip: where it is, and in the list at the end.
    const index = new TextEncoder().encode([...names, ...names].join('PK'));
    const bytes = new Uint8Array(padding + index.length);
    bytes.set(index, padding);
    return bytes.buffer;
  };
  it('is one of an ordinary length and size', () => {
    expect(drawsWhole(deck(1))).toBe(true);
    expect(drawsWhole(deck(60))).toBe(true);
    expect(drawsWhole(deck(61))).toBe(false);
    expect(drawsWhole(deck(10, 41 * 1024 * 1024))).toBe(false);
    // Nothing that reads as a deck: draw it in windows, which is the cheaper mistake.
    expect(drawsWhole(new Uint8Array([1, 2, 3]).buffer)).toBe(false);
  });
});
