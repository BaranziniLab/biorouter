import { useCallback, useMemo, type ReactElement } from 'react';
import type { Prompt } from '../../../a2ui/protocol';
import { useResolvedTheme } from '../../../contexts/ThemeContext';
import { artifactFileErrorMessage } from '../../../utils/artifactFileErrors';
import { describeUnsupportedFormat } from '../../../utils/formatSupport';
import DecisionHistory from '../../decisions/DecisionHistory';
import { ExternalLink, File } from '../../icons/app-icons';
import { Button } from '../../ui/button';
import { InfoTip } from '../../ui/info-tip';
import { formatBytes } from '../artifactIdentity';
import type { ArtifactFilePreview, ArtifactSource } from '../artifactTypes';
import {
  basenameFromPath,
  dirnameFromPath,
  extensionFromPath,
  resolveArtifactPath,
} from '../artifactUtils';
import { PREVIEW_COPY } from '../copy';
import DocumentPreview from '../DocumentPreview';
import { FolderListing } from '../files/FolderListing';
import type { ArtifactRenderError } from '../frameMessages';
import NotebookPreview from '../NotebookPreview';
import { PreviewSkeleton } from '../panel/panelControls';
import type { PanelEntry, PanelKey, PanelPlace } from '../panel/panelTypes';
import { placeFromArtifact } from '../panel/placeFromArtifact';
import type { PreviewState } from '../panel/previewState';
import { ArtifactBody } from './ArtifactBody';
import { ImageFilePreview } from './ImageFile';
import { ArtifactErrorState } from './StateMessage';
import { TextFilePreview } from './TextFile';
import { FileMenuProvider, PlainBar, fileActions } from './viewerBar';
import { ViewerEntryProvider, useShownRevision } from './viewerEntry';

/** Goes to a place: in this tab, or in a new one. */
export type OpenPlace = (place: PanelPlace, how: { newTab: boolean }) => void;

export interface PreviewBodyProps {
  panelKey: PanelKey;
  entry: PanelEntry;
  /** What the loader read for this entry (`usePanelContent`). */
  state: PreviewState;
  /** A tab that fades out is only looked at. */
  role: 'current' | 'outgoing';
  surface: 'chat' | 'replay';
  sessionId?: string;
  workingDir?: string;
  readOnly?: boolean;
  isResizing: boolean;
  onOpenPlace: OpenPlace;
  onDirty(): void;
  onRenderError?: (error: ArtifactRenderError) => void;
  /** A live chat only: what an answer's view asks goes to its composer (artifacts.md 3.8). */
  onPrompt?: Prompt;
}

/**
 * What a panel tab shows: every place except a website (`web/WebPageView.tsx`) and the start page.
 *
 * A viewer says what its bar holds as data (`useBarSpec`), keeps how it was looked at in the entry
 * (`useEntryView`), and goes to the line, page, sheet or zoom an opening names
 * (`panelStore.goTo`). The panel draws the bar, the tabs and the fade around it.
 */
export function PreviewBody(props: PreviewBodyProps): ReactElement {
  return (
    <ViewerEntryProvider key={props.entry.id} entry={props.entry}>
      <PlaceBody {...props} />
    </ViewerEntryProvider>
  );
}

function PlaceBody({
  entry,
  state,
  role,
  surface,
  sessionId,
  workingDir,
  readOnly = false,
  isResizing,
  onOpenPlace,
  onDirty,
  onRenderError,
  onPrompt,
}: PreviewBodyProps): ReactElement | null {
  const { place } = entry;
  const live = surface === 'chat' && !readOnly && role === 'current';
  const path =
    place.kind === 'file' ? (resolveArtifactPath(place.path, workingDir) ?? place.path) : null;
  const file = state.kind === 'file' ? state.preview : null;
  const fileKind =
    !file || file.kind === 'error'
      ? 'missing'
      : file.kind === 'directory' || file.kind === 'gitDirectory'
        ? 'folder'
        : 'file';
  const menuPath = file?.path ?? path;
  const loading = state.kind === 'loading';
  const menu = useMemo(
    () => (loading || menuPath === null ? [] : fileActions(menuPath, fileKind)),
    [fileKind, loading, menuPath]
  );
  useShownRevision(entry.id, file && 'revision' in file ? file.revision : undefined);

  const body = () => {
    if (state.kind === 'loading') return <PreviewSkeleton />;
    if (state.kind === 'error') {
      return (
        <>
          <PlainBar />
          <ArtifactErrorState message={state.message} path={path ?? undefined} />
        </>
      );
    }
    switch (place.kind) {
      case 'start':
      case 'web':
        return null;
      case 'decisions':
        // The one place individual decision calls are listed. Keyed by the opening, so a row
        // pressed in the summary applies its filter even to an open tab.
        return (
          <DecisionHistory
            key={place.sessionId}
            sessionId={place.sessionId}
            filter={place.filter}
            filterKey={entry.openedAt}
          />
        );
      case 'artifact':
        if (state.kind !== 'html' && state.kind !== 'mcpResource') return null;
        return (
          <ArtifactBody
            artifactKey={place.key}
            title={entry.title}
            state={state}
            sessionId={sessionId}
            isResizing={isResizing}
            onPrompt={live ? onPrompt : undefined}
            onDirty={role === 'current' ? onDirty : undefined}
            onRenderError={live ? onRenderError : undefined}
          />
        );
      case 'file':
        if (!file) return null;
        return (
          <FileBody
            file={file}
            line={place.line}
            mentionedOnly={place.mentionedOnly === true}
            isResizing={isResizing}
            sessionId={live ? sessionId : undefined}
            onOpenPlace={onOpenPlace}
            onDirty={role === 'current' ? onDirty : undefined}
          />
        );
    }
  };
  return <FileMenuProvider actions={menu}>{body()}</FileMenuProvider>;
}

/** A file or a folder, by what its bytes are. */
function FileBody({
  file,
  line,
  mentionedOnly,
  isResizing,
  sessionId,
  onOpenPlace,
  onDirty,
}: {
  file: ArtifactFilePreview;
  line?: number;
  mentionedOnly: boolean;
  isResizing: boolean;
  /** A live chat: what may be asked about, and what may review a page it wrote. */
  sessionId?: string;
  onOpenPlace: OpenPlace;
  onDirty?: () => void;
}): ReactElement | null {
  const resolvedTheme = useResolvedTheme();
  const openLink = useCallback(
    (artifact: ArtifactSource, newTab: boolean) =>
      onOpenPlace(placeFromArtifact(artifact), { newTab }),
    [onOpenPlace]
  );
  switch (file.kind) {
    case 'error':
      return (
        <>
          <PlainBar />
          <FileErrorState file={file} mentionedOnly={mentionedOnly} onOpenPlace={onOpenPlace} />
        </>
      );
    case 'directory':
    case 'gitDirectory':
      return (
        <>
          <PlainBar />
          <FolderListing key={file.path} path={file.path} onOpenPlace={onOpenPlace} />
        </>
      );
    case 'image':
      return <ImageFilePreview file={file} sessionId={sessionId} />;
    case 'document':
      return <DocumentPreview file={file} resolvedTheme={resolvedTheme} isResizing={isResizing} />;
    case 'binary':
      return (
        <>
          <PlainBar />
          <UnsupportedFile file={file} />
        </>
      );
    case 'text':
    case 'html':
      return extensionFromPath(file.path) === 'ipynb' ? (
        <NotebookPreview file={file} resolvedTheme={resolvedTheme} sourceLine={line} />
      ) : (
        <TextFilePreview
          file={file}
          resolvedTheme={resolvedTheme}
          onOpenArtifact={openLink}
          sourceLine={line}
          reviewPath={sessionId ? file.path : undefined}
          isResizing={isResizing}
          onDirty={onDirty}
        />
      );
  }
}

function FileErrorState({
  file,
  mentionedOnly,
  onOpenPlace,
}: {
  file: Extract<ArtifactFilePreview, { kind: 'error' }>;
  mentionedOnly: boolean;
  onOpenPlace: OpenPlace;
}) {
  // Main says these two the same way on purpose: it never tells whether a path outside the chat's
  // folders exists. Choosing the file in the system's own window is what lets this window read it.
  const notReadable =
    !mentionedOnly && (file.code === 'ENOENT' || file.error.startsWith('Access denied'));
  const files = window.electron?.panelFiles;
  return (
    <ArtifactErrorState
      // A path the assistant only NAMED never existed, so this does not say it was moved or
      // deleted. `mentionedOnly` survives only when nothing confirmed the path.
      message={
        notReadable
          ? PREVIEW_COPY.couldNotOpenPath
          : artifactFileErrorMessage(file, { mentionedOnly })
      }
      path={file.path}
      code={file.code}
      action={
        notReadable &&
        files && (
          <Button
            type="button"
            variant="secondary"
            size="sm"
            className="mt-2"
            onClick={() => {
              void files.choose('file', dirnameFromPath(file.path)).then((path) => {
                if (path) onOpenPlace({ kind: 'file', path }, { newTab: false });
              });
            }}
          >
            {PREVIEW_COPY.chooseIt}
          </Button>
        )
      }
    />
  );
}

/**
 * Text-decodable files are drawn as text (see isTextArtifact in the main process). Reaching here
 * means the bytes are genuinely binary (or the file is too large), so there is nothing to show.
 *
 * Where we know *which* format this is and why we decline it, say so. One generic sentence for a
 * .doc, a .heic and a .key leaves the user unable to tell whether their file is broken, the app is
 * broken, or the format was never supported.
 */
function UnsupportedFile({ file }: { file: Extract<ArtifactFilePreview, { kind: 'binary' }> }) {
  const unsupported = describeUnsupportedFormat(extensionFromPath(file.path));
  const name = basenameFromPath(file.path);
  // The name, `DOC · 24 KB` and one button (spec 3.8). Why it is not shown,
  // and what to do instead, is the InfoTip beside the format: one hover, one
  // Tab, and read aloud with the format line.
  const reason = [
    unsupported ? unsupported.reason : PREVIEW_COPY.binaryFallbackReason,
    unsupported?.suggestion,
  ]
    .filter(Boolean)
    .join(' ');
  return (
    <div data-testid="artifact-binary-file" className="br-preview-state">
      <File className="h-5 w-5 text-text-muted" aria-hidden="true" />
      <div className="text-label text-text-default">{name}</div>
      <div className="flex items-center gap-1 text-supporting text-text-muted">
        <span className="br-digits">
          {unsupported ? `${unsupported.label} · ` : ''}
          {formatBytes(file.size)}
        </span>
        <InfoTip label={name} help={reason} />
      </div>
      <Button
        type="button"
        variant="secondary"
        size="sm"
        className="mt-2"
        onClick={() => window.electron.openDirectoryInExplorer(file.path)}
      >
        <ExternalLink className="h-4 w-4" aria-hidden="true" />
        {PREVIEW_COPY.openFile}
      </Button>
    </div>
  );
}
