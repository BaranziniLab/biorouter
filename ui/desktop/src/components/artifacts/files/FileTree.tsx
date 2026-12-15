import { type ReactNode, useCallback, useMemo, useRef, useState } from 'react';
import { cn } from '../../../utils';
import {
  ChevronDown,
  ChevronRight,
  FileText,
  Folder,
  GitBranch,
  Search,
} from '../../icons/app-icons';
import type {
  ArtifactFileEntry,
  ArtifactFilePreview,
  ArtifactGitEntry,
  ArtifactGitStatus,
  ArtifactSource,
} from '../artifactTypes';
import { PREVIEW_COPY } from '../copy';
import { LOADING_PREVIEW, type ArtifactPreviewBodyProps } from '../panel/previewState';
import { PreviewBar, PreviewBarMeta, PreviewBarScope } from '../PreviewBar';

const gitStatusPresentation: Record<ArtifactGitStatus, { label: string; dotClass: string }> = {
  untracked: { label: 'Untracked', dotClass: 'bg-background-info' },
  modified: { label: 'Modified', dotClass: 'bg-background-warning' },
  staged: { label: 'Staged', dotClass: 'bg-background-success' },
  // ⚠ NOT the danger hue. A committed file is the settled, wanted state, and
  // the app's error colour said something had gone wrong with the file the user
  // had just finished with. Muted ink puts it where "nothing to do here"
  // belongs, beside `pushed`.
  committed: { label: 'Committed', dotClass: 'bg-text-muted' },
  pushed: { label: 'Pushed', dotClass: 'bg-text-muted' },
};

type ArtifactTreeDirectory = Extract<ArtifactFilePreview, { kind: 'directory' | 'gitDirectory' }>;
type ArtifactTreeEntry = ArtifactFileEntry | ArtifactGitEntry;

export function DirectoryTreePreview({
  directory,
  resolvedTheme,
  isResizing,
  onOpenArtifactInTab,
  renderBody,
}: {
  directory: ArtifactTreeDirectory;
  resolvedTheme: 'light' | 'dark';
  isResizing: boolean;
  onOpenArtifactInTab: (artifact: ArtifactSource) => void;
  /** Draws the selected file. A prop, because what draws it also draws this tree. */
  renderBody: (props: ArtifactPreviewBodyProps) => ReactNode;
}) {
  const isGitRepository = directory.kind === 'gitDirectory';
  const treeEntries = useMemo<ArtifactTreeEntry[]>(
    () =>
      directory.entries.map((entry) => {
        const incoming = entry as ArtifactTreeEntry & {
          relativePath?: string;
          parentPath?: string;
        };
        return {
          ...entry,
          relativePath: incoming.relativePath ?? entry.name,
          parentPath: incoming.parentPath ?? '',
        } as ArtifactTreeEntry;
      }),
    [directory.entries]
  );
  const [filter, setFilter] = useState('');
  const [expandedDirectories, setExpandedDirectories] = useState<Set<string>>(
    () =>
      new Set(
        treeEntries
          .filter((entry) => entry.isDirectory && entry.relativePath.split('/').length <= 2)
          .map((entry) => entry.relativePath)
      )
  );
  const [selectedEntry, setSelectedEntry] = useState<ArtifactTreeEntry | null>(null);
  const [selectedPreview, setSelectedPreview] = useState<ArtifactFilePreview | null>(null);
  const selectedRequestRef = useRef(0);
  const selectedFrameRef = useRef<HTMLIFrameElement | null>(null);

  const childEntries = useMemo(() => {
    const children = new Map<string, ArtifactTreeEntry[]>();
    for (const entry of treeEntries) {
      const siblings = children.get(entry.parentPath) ?? [];
      siblings.push(entry);
      children.set(entry.parentPath, siblings);
    }
    return children;
  }, [treeEntries]);

  const visibleEntries = useMemo(() => {
    const query = filter.trim().toLocaleLowerCase();
    const includedPaths = new Set<string>();
    if (query) {
      for (const entry of treeEntries) {
        if (!entry.relativePath.toLocaleLowerCase().includes(query)) continue;
        includedPaths.add(entry.relativePath);
        const segments = entry.relativePath.split('/');
        for (let index = 1; index < segments.length; index += 1) {
          includedPaths.add(segments.slice(0, index).join('/'));
        }
      }
    }

    const result: ArtifactTreeEntry[] = [];
    const appendChildren = (parentPath: string) => {
      for (const entry of childEntries.get(parentPath) ?? []) {
        if (query && !includedPaths.has(entry.relativePath)) continue;
        result.push(entry);
        if (entry.isDirectory && (query || expandedDirectories.has(entry.relativePath))) {
          appendChildren(entry.relativePath);
        }
      }
    };
    appendChildren('');
    return result;
  }, [childEntries, expandedDirectories, filter, treeEntries]);

  const openTreeFile = useCallback(async (entry: ArtifactTreeEntry) => {
    const request = selectedRequestRef.current + 1;
    selectedRequestRef.current = request;
    setSelectedEntry(entry);
    setSelectedPreview(null);
    try {
      let response: ArtifactFilePreview = await window.electron.readArtifactFile(entry.path);
      if (response.kind === 'html') {
        try {
          const prepared = await window.electron.prepareArtifactHtml({
            html: response.text,
          });
          response = { ...response, preparedHtml: prepared.html };
        } catch {
          response = { ...response, preparedHtml: response.text };
        }
      }
      if (selectedRequestRef.current === request) setSelectedPreview(response);
    } catch (cause) {
      if (selectedRequestRef.current !== request) return;
      setSelectedPreview({
        kind: 'error',
        title: entry.name,
        path: entry.path,
        error: cause instanceof Error ? cause.message : 'Could not open this folder file.',
        found: false,
      });
    }
  }, []);

  return (
    // The rail is real structure, so it keeps its hairline — but not a second
    // ground: both halves sit on the panel's, divided by the one border. The
    // directory's name is the bar's; its branch is the bar's meta.
    <div className="flex h-full min-h-0" data-preview-opaque="">
      {directory.kind === 'gitDirectory' && (
        <PreviewBarMeta>
          <span
            data-testid="artifact-directory-branch"
            className="br-preview-bar__ident"
            title={directory.branch}
          >
            {directory.branch}
          </span>
        </PreviewBarMeta>
      )}
      <div className="br-preview-rail">
        {/* The rail's header is the filter, one 32px row (the bar's height), so
            the two hairlines either side of the seam line up. The field in it is
            the app's filled field (`.br-field`: a fill at rest, the strong step
            under the pointer, an edge only while focused; R-27), 24px tall. */}
        <label className="br-preview-rail__filter">
          <Search className="br-preview-rail__glyph" aria-hidden="true" />
          <input
            type="search"
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
            placeholder={PREVIEW_COPY.filterFiles}
            aria-label={isGitRepository ? PREVIEW_COPY.filterRepository : PREVIEW_COPY.filterFolder}
            className="br-field br-preview-rail__input border"
          />
        </label>
        <div
          role="tree"
          aria-label={`${directory.title} ${isGitRepository ? 'repository' : 'folder'} files`}
          className="min-h-0 flex-1 overflow-auto p-1.5"
        >
          {visibleEntries.map((entry) => {
            const depth = entry.relativePath.split('/').length - 1;
            const status = isGitRepository
              ? gitStatusPresentation[(entry as ArtifactGitEntry).status]
              : null;
            const selected = selectedEntry?.relativePath === entry.relativePath;
            const expanded = filter.trim() !== '' || expandedDirectories.has(entry.relativePath);
            // Git status is said ONCE on the row: a coloured dot, with the word in
            // the row's name and tooltip (no coloured name, no legend).
            const name = [
              entry.name,
              status?.label,
              selected ? PREVIEW_COPY.currentlyViewing : null,
            ]
              .filter(Boolean)
              .join(', ');
            return (
              <button
                type="button"
                role="treeitem"
                aria-expanded={entry.isDirectory ? expanded : undefined}
                aria-selected={selected}
                aria-current={selected ? 'true' : undefined}
                aria-label={name}
                key={entry.relativePath}
                title={status ? `${entry.relativePath} · ${status.label}` : entry.relativePath}
                onClick={(event) => {
                  if (event.detail > 1) return;
                  if (!entry.isDirectory) {
                    void openTreeFile(entry);
                    return;
                  }
                  setExpandedDirectories((current) => {
                    const next = new Set(current);
                    if (next.has(entry.relativePath)) next.delete(entry.relativePath);
                    else next.add(entry.relativePath);
                    return next;
                  });
                }}
                onDoubleClick={() => {
                  if (entry.isDirectory) return;
                  onOpenArtifactInTab({
                    kind: 'file',
                    title: entry.name,
                    path: entry.path,
                  });
                }}
                className={cn(
                  // A row in a list, not a card: selection is a fill, never a lift.
                  'group flex h-7 w-full min-w-0 items-center gap-1.5 rounded-element px-1.5 text-left text-secondary text-text-default transition-colors',
                  selected ? 'bg-overlay-selected' : 'hover:bg-overlay-hover'
                )}
                style={{ paddingLeft: `${6 + depth * 12}px` }}
              >
                {entry.isDirectory ? (
                  expanded ? (
                    <ChevronDown
                      className="h-3.5 w-3.5 shrink-0 text-text-subtle"
                      aria-hidden="true"
                    />
                  ) : (
                    <ChevronRight
                      className="h-3.5 w-3.5 shrink-0 text-text-subtle"
                      aria-hidden="true"
                    />
                  )
                ) : (
                  <span className="flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                    {status && <span className={cn('h-1.5 w-1.5', status.dotClass)} />}
                  </span>
                )}
                {entry.isDirectory ? (
                  <Folder className="h-3.5 w-3.5 shrink-0 text-text-muted" aria-hidden="true" />
                ) : (
                  <FileText className="h-3.5 w-3.5 shrink-0 text-text-muted" aria-hidden="true" />
                )}
                <span className="min-w-0 flex-1 truncate">{entry.name}</span>
              </button>
            );
          })}
          {visibleEntries.length === 0 && (
            <div className="px-2 py-6 text-center text-supporting text-text-muted">
              {filter.trim() ? PREVIEW_COPY.noMatchingFiles : PREVIEW_COPY.emptyFolder}
            </div>
          )}
        </div>
      </div>
      <div className="flex min-w-0 flex-1 flex-col">
        {selectedEntry ? (
          // The selected file gets its own 32px bar beside the rail's filter, so
          // the two hairlines meet at the seam and the file's count, Copy and
          // view switch sit over the file, not under the folder's name.
          <PreviewBarScope>
            <PreviewBar
              name={selectedEntry.name}
              path={selectedEntry.path}
              className="br-preview-bar--pane"
            />
            <div className="relative min-h-0 flex-1">
              {renderBody({
                preview: selectedPreview
                  ? { kind: 'file', preview: selectedPreview }
                  : LOADING_PREVIEW,
                artifact: { kind: 'file', title: selectedEntry.name, path: selectedEntry.path },
                resolvedTheme,
                isResizing,
                trustedFrameRef: selectedFrameRef,
                onOpenArtifactInTab,
                // A directory tree only ever selects files, never URLs, so there
                // is no live page to be browsing here.
                isBrowsingUrl: false,
              })}
            </div>
          </PreviewBarScope>
        ) : (
          // One line, no paragraph (spec 3.8): the tree beside it explains itself.
          // A git folder is not a GitHub one, so it never wears GitHub's mark (a
          // third-party brand): the branch glyph, the thing the bar above names.
          <div className="br-preview-state">
            {isGitRepository ? (
              <GitBranch className="h-5 w-5 text-text-subtle" aria-hidden="true" />
            ) : (
              <Folder className="h-5 w-5 text-text-subtle" aria-hidden="true" />
            )}
            <div className="text-body text-text-muted">{PREVIEW_COPY.selectFile}</div>
          </div>
        )}
      </div>
    </div>
  );
}
