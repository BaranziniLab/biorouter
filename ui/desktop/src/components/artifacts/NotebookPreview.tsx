import { useMemo, useState } from 'react';
import { Prism as SyntaxHighlighter } from 'react-syntax-highlighter';
import { useThemeFamily, type ThemeFamily } from '../../contexts/ThemeContext';
import { useFontSize } from '../../hooks/useFontSize';
import { CODE_FONT_FAMILY, codeThemesByFamily } from '../../styles/codeTheme';
import { pictureMark } from '../../utils/pictureMark';
import MarkdownContent from '../MarkdownContent';
import { ArtifactFrame } from './ArtifactFrame';
import type { ArtifactFilePreview } from './artifactTypes';
import { normalizeCodeLanguage, sandboxedSurface } from './artifactUtils';
import { PREVIEW_COPY } from './copy';
import { inertHtml, inertMarkup } from './inertHtml';
import { sandboxFontBody, sandboxFontStyles } from './previewFonts';
import type { BarSpec } from './panel/barSpec';
import { CodeBlock } from './viewers/CodeBlock';
import { useRawView } from './viewers/useRawView';
import { copyTextAction, useViewerBar } from './viewers/viewerBar';
import digitsFont from '../../../public/fonts/files/schibsted-grotesk-latin-wght-normal.woff2?url&inline';

type NotebookFile = Extract<ArtifactFilePreview, { kind: 'text' | 'html' }>;

type NotebookOutput = {
  output_type?: string;
  text?: string | string[];
  data?: Record<string, unknown>;
  ename?: string;
  evalue?: string;
  traceback?: string[];
};

type NotebookCell = {
  cell_type?: string;
  source?: string | string[];
  execution_count?: number | null;
  outputs?: NotebookOutput[];
};

type Notebook = {
  cells: NotebookCell[];
  metadata?: {
    kernelspec?: { display_name?: string; language?: string };
    language_info?: { name?: string };
  };
};

function joined(value: unknown) {
  if (typeof value === 'string') return value;
  if (Array.isArray(value) && value.every((item) => typeof item === 'string')) {
    return value.join('');
  }
  return '';
}

// The app's digits-only face (styles/figures.css), for a table's numbers:
// Schibsted's tabular figures also widen its points and commas ("5 . 5"). Only
// a document with table cells carries it, because it is the body font again.
const digitsFace =
  `@font-face{font-family:"Schibsted Grotesk Digits";font-weight:400 700;unicode-range:U+0030-0039;` +
  `font-feature-settings:"tnum";src:url("${digitsFont}") format("woff2")}`;

function sandboxDigits(themeFamily: ThemeFamily, html: string) {
  if (!/<td\b/i.test(html)) return '';
  return themeFamily === 'alma-mater'
    ? 'td{font-variant-numeric:tabular-nums}'
    : `${digitsFace}td{font-family:"Schibsted Grotesk Digits",${sandboxFontBody(themeFamily)}}`;
}

// Each output is a separate document with no access to the app stylesheet. Both
// the palette and font data come from the application, independent of the notebook.
function safeNotebookHtml(
  html: string,
  resolvedTheme: 'light' | 'dark',
  themeFamily: ThemeFamily,
  fontScale: number
) {
  const { background, foreground, border, muted, fill, selection } = sandboxedSurface(
    themeFamily,
    resolvedTheme
  );
  const page = inertHtml(html);
  const output = `${page.head.innerHTML}${page.body.innerHTML}`;
  // pandas can emit a grid via <table border="1">. Reset those edges before
  // drawing the shared table's row rules and forced-colors outline.
  return inertMarkup(
    inertHtml(`<!doctype html><html><head><meta charset="utf-8">
    <style>
      ${sandboxFontStyles(themeFamily, html)}
      html,body{margin:0;color:${foreground};background:${background};font:calc(14px * ${fontScale})/calc(20px * ${fontScale}) ${sandboxFontBody(themeFamily)}}
      .output{box-sizing:border-box;padding:8px 0;overflow-x:auto}
      img,svg{max-width:100%;height:auto}
      table{border:1px solid transparent;background:${fill};background-clip:padding-box;border-collapse:separate;border-spacing:0;border-radius:0;overflow:hidden;font-variant-numeric:lining-nums}
      td,th{border:0;border-top:1px solid ${border};padding:8px 12px;text-align:right;font-weight:400;line-height:calc(22px * ${fontScale})}
      thead tr:first-child>*,table>tbody:first-child>tr:first-child>*{border-top:0}
      thead th{color:${muted};font-size:calc(12px * ${fontScale});line-height:calc(16px * ${fontScale});font-weight:600}
      tbody th{color:${muted}}
      @media (forced-colors:active){table{border-color:CanvasText}}
      ${sandboxDigits(themeFamily, html)}
      ::selection{background:${selection}}
    </style></head><body><div class="output">${output}</div></body></html>`)
  );
}

/**
 * An output a cell wrote as HTML, in a frame of its own: its words can be selected, asked about and
 * copied like the rest of the notebook's. The frame is as tall as what it holds; a long table
 * scrolls in it past the height main.css gives it.
 */
function NotebookHtml({ html, place }: { html: string; place: string }) {
  const [height, setHeight] = useState<number>();
  return (
    // The scale its text is at, which is how a frame's menu finds its place on the page.
    <div data-preview-zoom="100" className="br-paper-nb-frame" style={{ height }}>
      <ArtifactFrame
        artifactKey={place}
        title="HTML notebook output"
        html={html}
        prepared
        inert
        place="panel"
        hideTitle={false}
        onHeight={setHeight}
      />
    </div>
  );
}

/** The panel's code size (13/21, preview-panel.css), not the chat fence's 12/20. */
const PANEL_CODE_TYPE = {
  fontSize: 'var(--panel-code)',
  lineHeight: 'var(--panel-code--line-height)',
};

function NotebookOutputView({
  output,
  resolvedTheme,
  themeFamily,
  fontScale,
  place,
}: {
  output: NotebookOutput;
  resolvedTheme: 'light' | 'dark';
  themeFamily: ThemeFamily;
  fontScale: number;
  /** Its cell and its number there, which no other output has. */
  place: string;
}) {
  if (output.output_type === 'error') {
    const traceback =
      output.traceback?.join('\n') || [output.ename, output.evalue].filter(Boolean).join(': ');
    return (
      <pre className="br-paper-nb-error overflow-auto whitespace-pre-wrap font-mono">
        {traceback || 'Notebook execution failed.'}
      </pre>
    );
  }

  const stream = joined(output.text);
  if (stream) {
    return <pre className="br-paper-nb-stream overflow-auto font-mono">{stream}</pre>;
  }

  const data = output.data ?? {};
  const png = joined(data['image/png']);
  if (png) {
    return (
      <div className="br-paper-nb-figure overflow-auto">
        <img
          {...pictureMark()}
          src={`data:image/png;base64,${png.replace(/\s/g, '')}`}
          alt="Notebook output"
        />
      </div>
    );
  }

  const jpeg = joined(data['image/jpeg']);
  if (jpeg) {
    return (
      <div className="br-paper-nb-figure overflow-auto">
        <img
          {...pictureMark()}
          src={`data:image/jpeg;base64,${jpeg.replace(/\s/g, '')}`}
          alt="Notebook output"
        />
      </div>
    );
  }

  const svg = joined(data['image/svg+xml']);
  if (svg) {
    return (
      <div className="br-paper-nb-figure overflow-auto">
        <img
          {...pictureMark()}
          src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`}
          alt="Notebook output"
        />
      </div>
    );
  }

  const html = joined(data['text/html']);
  if (html) {
    return (
      <NotebookHtml
        html={safeNotebookHtml(html, resolvedTheme, themeFamily, fontScale)}
        place={place}
      />
    );
  }

  const markdown = joined(data['text/markdown']);
  if (markdown) {
    return <MarkdownContent content={markdown} className="br-paper-prose" variant="document" />;
  }

  const plain = joined(data['text/plain']);
  if (plain) {
    return <pre className="br-paper-nb-stream overflow-auto font-mono">{plain}</pre>;
  }

  const json = data['application/json'];
  if (json !== undefined) {
    // Structured data is code-like, so it is highlighted like the cell above it
    // — on the paper, not in a well: an output is the notebook's answer, and
    // the well is reserved for the source that produced it.
    return (
      <SyntaxHighlighter
        style={codeThemesByFamily[themeFamily][resolvedTheme]}
        language="json"
        PreTag="div"
        customStyle={{
          margin: 0,
          padding: '2px 16px',
          background: 'transparent',
          ...PANEL_CODE_TYPE,
        }}
        codeTagProps={{ style: { fontFamily: CODE_FONT_FAMILY, whiteSpace: 'pre-wrap' } }}
      >
        {typeof json === 'string' ? json : JSON.stringify(json, null, 2)}
      </SyntaxHighlighter>
    );
  }

  return null;
}

/**
 * The notebook as it is read: each cell's words and code, a blank line between. The file itself
 * (Raw) is JSON with every picture in it, which is no use in a message.
 */
function readableText(notebook: Notebook): string {
  return notebook.cells
    .map((cell) => joined(cell.source).trim())
    .filter(Boolean)
    .join('\n\n');
}

export default function NotebookPreview({
  file,
  resolvedTheme,
  sourceLine,
}: {
  file: NotebookFile;
  resolvedTheme: 'light' | 'dark';
  sourceLine?: number;
}) {
  const parsed = useMemo(() => {
    try {
      const value = JSON.parse(file.text) as Partial<Notebook>;
      if (!Array.isArray(value.cells)) throw new Error('Notebook cells are missing.');
      return { notebook: value as Notebook, error: null };
    } catch (cause) {
      return {
        notebook: null,
        error: cause instanceof Error ? cause.message : 'Could not read this notebook.',
      };
    }
  }, [file.text]);

  const { showRaw, switched, scrollerRef, view } = useRawView({ renderable: true, sourceLine });
  const copied = showRaw || !parsed.notebook ? file.text : readableText(parsed.notebook);
  useViewerBar(useMemo<BarSpec>(() => ({ view, copy: copyTextAction(copied) }), [copied, view]));

  return (
    // Paper, like every other text preview (see TextFilePreview): no cell cards.
    // A cell is vertical rhythm on the page; a code cell's source sits in the
    // same faint well a fenced block uses, its prompt hanging in the margin.
    <div className="br-paper flex h-full min-h-0 flex-col">
      <div
        ref={scrollerRef}
        className="br-paper-scroll min-h-0 flex-1 overflow-auto"
        data-preview-scroller=""
        data-view={showRaw ? 'code' : undefined}
      >
        <div
          key={showRaw ? 'raw' : 'rendered'}
          className="br-preview-view"
          data-enter={switched ? '' : undefined}
        >
          {showRaw ? (
            <CodeBlock
              text={file.text}
              language="json"
              resolvedTheme={resolvedTheme}
              sourceLine={sourceLine}
            />
          ) : parsed.notebook ? (
            <NotebookCells notebook={parsed.notebook} resolvedTheme={resolvedTheme} />
          ) : (
            <div className="br-preview-state">
              <p className="br-preview-state__line text-body text-text-muted">
                {PREVIEW_COPY.notebookUnreadable(parsed.error ?? '')}
              </p>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function NotebookCells({
  notebook,
  resolvedTheme,
}: {
  notebook: Notebook;
  resolvedTheme: 'light' | 'dark';
}) {
  const themeFamily = useThemeFamily();
  const { fontScale } = useFontSize();
  // Normalised: an IRkernel notebook declares `R`, and Prism's registry is
  // case-sensitive, so its cells used to render as unhighlighted text.
  const language = normalizeCodeLanguage(
    notebook.metadata?.language_info?.name || notebook.metadata?.kernelspec?.language || 'python'
  );
  return (
    <div className="br-preview-measure br-paper-nb">
      {notebook.cells.map((cell, index) => {
        const source = joined(cell.source);
        const executionLabel = cell.execution_count ?? ' ';
        if (cell.cell_type === 'markdown') {
          return (
            <section
              key={index}
              aria-label={`Markdown cell ${index + 1}`}
              className="br-paper-nb-cell"
              data-kind="markdown"
            >
              <MarkdownContent content={source} className="br-paper-prose" variant="document" />
            </section>
          );
        }

        if (cell.cell_type === 'code') {
          return (
            <section
              key={index}
              aria-label={`Code cell ${index + 1}`}
              className="br-paper-nb-cell"
              data-kind="code"
            >
              {/* The execution prompt: mono metadata, `tabular-nums` so the
                      counter does not shift as it widens. */}
              <div className="br-paper-nb-prompt" aria-hidden="true">
                [{executionLabel}]
              </div>
              <div className="br-paper-well br-paper-nb-source">
                <SyntaxHighlighter
                  style={codeThemesByFamily[themeFamily][resolvedTheme]}
                  language={language}
                  PreTag="div"
                  customStyle={{
                    margin: 0,
                    padding: '12px 16px',
                    background: 'transparent',
                    ...PANEL_CODE_TYPE,
                  }}
                  codeTagProps={{
                    style: { fontFamily: CODE_FONT_FAMILY, whiteSpace: 'pre' },
                  }}
                >
                  {source.replace(/\r?\n$/, '')}
                </SyntaxHighlighter>
              </div>
              {(cell.outputs?.length ?? 0) > 0 && (
                <div className="br-paper-nb-outputs">
                  {cell.outputs?.map((output, outputIndex) => (
                    <div key={outputIndex} className="br-paper-nb-output">
                      <NotebookOutputView
                        output={output}
                        resolvedTheme={resolvedTheme}
                        themeFamily={themeFamily}
                        fontScale={fontScale}
                        place={`cell ${index + 1}, output ${outputIndex + 1}`}
                      />
                    </div>
                  ))}
                </div>
              )}
            </section>
          );
        }

        return (
          <section
            key={index}
            aria-label={`Raw cell ${index + 1}`}
            className="br-paper-nb-cell"
            data-kind="raw"
          >
            <pre className="br-paper-nb-stream overflow-auto font-mono">{source}</pre>
          </section>
        );
      })}
    </div>
  );
}
