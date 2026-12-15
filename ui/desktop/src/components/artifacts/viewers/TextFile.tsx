import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { InfoTip } from '../../ui/info-tip';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import {
  extensionFromPath,
  isDelimitedPath,
  isMarkdownPath,
  languageForText,
  parseDelimitedTable,
} from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import DelimitedTable from '../DelimitedTable';
import MarkdownDocument from '../MarkdownDocument';
import { PreviewBarActions, PreviewBarMeta } from '../PreviewBar';
import { CopyButton, ViewSwitch } from './BarControls';
import { CodeBlock, countLines, MAX_LINE_NUMBERED_LINES, MAX_TABLE_ROWS } from './CodeBlock';
import { LocalHtmlPreview } from './LocalHtml';

// A written `.md` report and a written `.csv` table are the agent's output, not
// its source code — showing raw markup would make the user read the syntax to
// find the content. Both stay one click from the raw text. Everything else is a
// script, and gets highlighted and line-numbered.
//
// PAPER. Every branch below sits on `.br-paper` — the page ground
// (`--background-default`), which is byte-for-byte the ground an Auto
// Visualiser chart paints, so a report, its table and its figure read as one
// family of surface. The scroller is a size container and the content column is
// the chat measure (760px) centred in it; content that is naturally wider (a
// wide table, a long code line) keeps the column's LEFT edge and runs on to the
// right, so every kind shares one left edge at any panel width. The bar above
// (PreviewBar) starts on that same edge.
export function TextFilePreview({
  file,
  resolvedTheme,
  onOpenArtifact,
  sourceLine,
  reviewPath,
}: {
  file: Extract<ArtifactFilePreview, { kind: 'text' | 'html' }>;
  resolvedTheme: 'light' | 'dark';
  onOpenArtifact?: (artifact: ArtifactSource) => void;
  sourceLine?: number;
  reviewPath?: string;
}) {
  const markdown = isMarkdownPath(file.path);
  const delimited = isDelimitedPath(file.path);
  const html = file.kind === 'html';
  const renderable = markdown || delimited || html;
  const [showRaw, setShowRaw] = useState(sourceLine !== undefined);
  useEffect(() => {
    if (sourceLine !== undefined) setShowRaw(true);
  }, [sourceLine]);
  // Each view keeps its own scroll position: switching back lands where you were.
  const scrollerRef = useRef<HTMLDivElement>(null);
  const scrollByViewRef = useRef<{ raw: number; rendered: number }>({ raw: 0, rendered: 0 });
  const viewSwitchedRef = useRef(false);
  const switchView = (raw: boolean) => {
    if (raw === showRaw) return;
    viewSwitchedRef.current = true;
    const scroller = scrollerRef.current;
    if (scroller) scrollByViewRef.current[showRaw ? 'raw' : 'rendered'] = scroller.scrollTop;
    setShowRaw(raw);
  };
  useLayoutEffect(() => {
    const scroller = scrollerRef.current;
    if (scroller) scroller.scrollTop = scrollByViewRef.current[showRaw ? 'raw' : 'rendered'];
  }, [showRaw]);

  const lineCount = useMemo(() => countLines(file.text), [file.text]);
  const showingCode = showRaw || !renderable;
  // Parsed once: the table renders these rows and the bar states their count.
  const tableRows = useMemo(
    () =>
      delimited
        ? parseDelimitedTable(file.text, extensionFromPath(file.path) === 'tsv' ? '\t' : ',')
        : null,
    [delimited, file.path, file.text]
  );

  const code = (
    <CodeBlock
      text={file.text}
      language={languageForText(file.path, file.mimeType, file.text)}
      resolvedTheme={resolvedTheme}
      sourceLine={sourceLine}
    />
  );

  const totalRows = tableRows && tableRows.length > 0 ? tableRows.length - 1 : null;
  const hiddenRows = totalRows !== null ? Math.max(0, totalRows - MAX_TABLE_ROWS) : 0;
  const countText = showingCode
    ? `${lineCount.toLocaleString()} line${lineCount === 1 ? '' : 's'}`
    : totalRows !== null
      ? hiddenRows > 0
        ? PREVIEW_COPY.rowsShown(MAX_TABLE_ROWS, totalRows)
        : `${totalRows.toLocaleString()} row${totalRows === 1 ? '' : 's'}`
      : null;
  const lineNotice =
    showingCode &&
    sourceLine !== undefined &&
    (sourceLine > lineCount || lineCount > MAX_LINE_NUMBERED_LINES)
      ? sourceLine > lineCount
        ? PREVIEW_COPY.lineOutsideFile
        : PREVIEW_COPY.lineTooLarge
      : null;
  const viewOptions = [
    { value: 'rendered' as const, label: delimited ? PREVIEW_COPY.table : PREVIEW_COPY.preview },
    { value: 'raw' as const, label: PREVIEW_COPY.raw },
  ];

  return (
    <div className="br-paper flex h-full min-h-0 flex-col">
      <PreviewBarMeta>
        {/* The count yields first, and whole: it never pushes the name or the
            controls out of the bar (main.css, `.br-paper-strip-count`). */}
        {countText && (
          <span data-testid="artifact-strip-count" className="br-paper-strip-count">
            <span>{countText}</span>
          </span>
        )}
        {hiddenRows > 0 && !showingCode && (
          <InfoTip
            label={countText ?? PREVIEW_COPY.table}
            help={PREVIEW_COPY.rowsCapHint(hiddenRows)}
          />
        )}
        {lineNotice && (
          <span role="status" className="br-preview-bar__notice">
            {lineNotice}
          </span>
        )}
      </PreviewBarMeta>
      <PreviewBarActions>
        <CopyButton text={file.text} />
        {renderable && (
          <ViewSwitch
            value={showRaw ? 'raw' : 'rendered'}
            options={viewOptions}
            onChange={(next) => switchView(next === 'raw')}
          />
        )}
      </PreviewBarActions>
      {/* One ground for every view. The code view used to switch to
          --background-code here; on paper it does not need to, because every
          family's syntax palette is ALSO measured against --background-default
          (scripts/generate-themes.mjs, "paper ground"), and in light that ground
          only raises the ratios. */}
      <div
        ref={scrollerRef}
        data-preview-scroller=""
        className="br-paper-scroll min-h-0 flex-1 overflow-auto"
        data-view={showingCode ? 'code' : markdown ? 'prose' : html ? 'html' : 'table'}
      >
        {/* Keyed by view, so Preview ↔ Raw is a short fade of the incoming view
            (preview-panel.css) rather than a hard swap. */}
        <div
          key={showingCode ? 'raw' : 'rendered'}
          className="br-preview-view"
          data-enter={viewSwitchedRef.current ? '' : undefined}
        >
          {showingCode ? (
            code
          ) : markdown ? (
            <MarkdownDocument text={file.text} path={file.path} onOpenArtifact={onOpenArtifact} />
          ) : html ? (
            <LocalHtmlPreview
              html={file.preparedHtml ?? file.text}
              title={file.title}
              path={reviewPath}
              revision={file.revision}
              theme={resolvedTheme}
            />
          ) : (
            <DelimitedTable rows={tableRows ?? []} maxRows={MAX_TABLE_ROWS} />
          )}
        </div>
      </div>
    </div>
  );
}
