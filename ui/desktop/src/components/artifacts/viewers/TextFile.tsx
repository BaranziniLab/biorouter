import { useMemo } from 'react';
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
import type { BarSpec } from '../panel/barSpec';
import { CodeBlock, countLines, MAX_LINE_NUMBERED_LINES, MAX_TABLE_ROWS } from './CodeBlock';
import { ContentCorner, CornerPill, CornerText } from './ContentCorner';
import { LocalHtmlPreview } from './LocalHtml';
import { useFrameZoom } from './useFrameZoom';
import { useRawView } from './useRawView';
import { copyTextAction, useViewerBar } from './viewerBar';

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
// right, so every kind shares one left edge at any panel width.
export function TextFilePreview({
  file,
  resolvedTheme,
  onOpenArtifact,
  sourceLine,
  reviewPath,
  isResizing,
  onDirty,
}: {
  file: Extract<ArtifactFilePreview, { kind: 'text' | 'html' }>;
  resolvedTheme: 'light' | 'dark';
  onOpenArtifact?: (artifact: ArtifactSource, newTab: boolean) => void;
  sourceLine?: number;
  reviewPath?: string;
  isResizing?: boolean;
  onDirty?: () => void;
}) {
  const markdown = isMarkdownPath(file.path);
  const delimited = isDelimitedPath(file.path);
  const html = file.kind === 'html';
  const { showRaw, switched, scrollerRef, previewScroll, notePreviewScroll, view } = useRawView({
    renderable: markdown || delimited || html,
    scrollsInside: delimited || html,
    sourceLine,
    label: delimited ? PREVIEW_COPY.table : PREVIEW_COPY.preview,
  });

  const lineCount = useMemo(() => countLines(file.text), [file.text]);
  const tableRows = useMemo(
    () =>
      delimited
        ? parseDelimitedTable(file.text, extensionFromPath(file.path) === 'tsv' ? '\t' : ',')
        : null,
    [delimited, file.path, file.text]
  );
  const totalRows = tableRows ? Math.max(0, tableRows.length - 1) : 0;
  const hiddenRows = Math.max(0, totalRows - MAX_TABLE_ROWS);
  const lineNotice =
    !showRaw || sourceLine === undefined
      ? null
      : sourceLine > lineCount
        ? PREVIEW_COPY.lineOutsideFile
        : lineCount > MAX_LINE_NUMBERED_LINES
          ? PREVIEW_COPY.lineTooLarge
          : null;

  const zoom = useFrameZoom();
  const zoomItems = html && !showRaw ? zoom.actions : undefined;
  useViewerBar(
    useMemo<BarSpec>(
      () => ({ view, copy: copyTextAction(file.text), more: zoomItems }),
      [file.text, view, zoomItems]
    )
  );

  return (
    <div className="br-paper br-viewer flex h-full min-h-0 flex-col">
      {/* One ground for every view. The code view used to switch to
          --background-code here; on paper it does not need to, because every
          family's syntax palette is ALSO measured against --background-default
          (scripts/generate-themes.mjs, "paper ground"), and in light that ground
          only raises the ratios. */}
      <div
        ref={scrollerRef}
        data-preview-scroller=""
        className="br-paper-scroll min-h-0 flex-1 overflow-auto"
        data-view={showRaw ? 'code' : markdown ? 'prose' : html ? 'html' : 'table'}
      >
        {/* Keyed by view, so Preview ↔ Raw is a short fade of the incoming view
            (preview-panel.css) rather than a hard swap. */}
        <div
          key={showRaw ? 'raw' : 'rendered'}
          className="br-preview-view"
          data-enter={switched ? '' : undefined}
        >
          {showRaw ? (
            <CodeBlock
              text={file.text}
              language={languageForText(file.path, file.mimeType, file.text)}
              resolvedTheme={resolvedTheme}
              sourceLine={sourceLine}
            />
          ) : markdown ? (
            <MarkdownDocument text={file.text} path={file.path} onOpenArtifact={onOpenArtifact} />
          ) : html ? (
            <LocalHtmlPreview
              html={file.preparedHtml ?? file.text}
              title={file.title}
              path={reviewPath}
              revision={file.revision}
              zoom={zoom}
              isResizing={isResizing}
              onDirty={onDirty}
              initialScroll={previewScroll}
              onScroll={notePreviewScroll}
            />
          ) : (
            <DelimitedTable
              rows={tableRows ?? []}
              maxRows={MAX_TABLE_ROWS}
              initialScroll={previewScroll}
              onScroll={notePreviewScroll}
            />
          )}
        </div>
      </div>
      {lineNotice ? (
        <ContentCorner>
          <CornerPill>
            <CornerText role="status">{lineNotice}</CornerText>
          </CornerPill>
        </ContentCorner>
      ) : hiddenRows > 0 && !showRaw ? (
        <ContentCorner>
          <CornerPill>
            <CornerText count data-testid="artifact-rows-shown">
              {PREVIEW_COPY.rowsShown(MAX_TABLE_ROWS, totalRows)}
            </CornerText>
            <InfoTip
              label={PREVIEW_COPY.rowsShown(MAX_TABLE_ROWS, totalRows)}
              help={PREVIEW_COPY.rowsCapHint(hiddenRows)}
            />
          </CornerPill>
        </ContentCorner>
      ) : null}
    </div>
  );
}
