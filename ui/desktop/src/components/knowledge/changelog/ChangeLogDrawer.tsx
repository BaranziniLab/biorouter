import { useMemo, useState, type ReactNode } from 'react';
import type { ChangeKind, HistoryEntry } from '../../../api/types.gen';
import { AlertCircle, Eye, History, RotateCcw } from '../../icons/app-icons';
import { Badge } from '../../ui/badge';
import { EmptyState } from '../../ui/empty-state';
import { IconAction, RowActions, type RowActionItem } from '../../ui/row-actions';
import { Sheet, SheetContent, SheetTitle } from '../../ui/sheet';
import { knowledgeCopy } from '../copy';
import { KnowledgePaneHeader } from '../KnowledgePaneHeader';
import { useKnowledge } from '../KnowledgeContext';
import { useHistory } from '../hooks/useHistory';
import { ChangeKindChip } from './ChangeKindChip';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import { toastError } from '../../../toasts';
import { rowTime, rowTimeTitle } from '../../workflows/shared/rowTime';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPreview: (sha: string) => void;
  onRestored: () => void;
}

const ALL_KINDS: ChangeKind[] = ['ingest', 'link', 'flag', 'query', 'lint', 'restore', 'manual'];

/**
 * An entry's time in the one compact form every list meta uses ("now", "5m", "3h", "4d", then
 * "Oct 7"), with the full date in its tooltip (V3-22). It is `rowTime`, shared with the
 * Workflows and Applications rows; the drawer used to spell its own "11m ago".
 */
function entryTime(iso: string): ReactNode | undefined {
  const when = new Date(iso);
  const text = rowTime(when);
  // `undefined`, not an empty element: RowActions reserves its meta slot for any truthy node.
  if (!text) return undefined;
  return (
    <time
      className="tabular-nums"
      dateTime={when.toISOString()}
      title={rowTimeTitle(when) ?? undefined}
    >
      {text}
    </time>
  );
}

/**
 * What changed in this knowledge base, and when (ui-spec §4.10).
 *
 * Four corrections over the drawer this replaces:
 *
 * - **Width is `--knowledge-rail-detail`**, so the drawer and the workspace's
 *   detail rail are the same object at the same width instead of two arbitrary
 *   numbers (420 here, 340 there).
 * - **The header is Crew's pane header** (spec 3.12): 44px, `bg-sidebar`, a
 *   `text-label` title and a ghost round close with a Tooltip, the same one the
 *   node and edge previews draw.
 * - **Kind filters are real toggle buttons**, through `Badge asChild` so the
 *   chip IS the button and takes the global focus fill. They used to be ~20px
 *   lowercase words with no background at all in the unselected state, so the
 *   filter row read as a run of prose.
 * - **`tint-interactive` comes off the entry rows.** The targets are the two
 *   buttons inside them; a row that lights up under the pointer and does nothing
 *   when clicked is a promise the surface does not keep. The row keeps
 *   `.biorouter-list-row` for its hairline.
 * - **Actions appear on intent** (V3-10). A row rests as its kind, its time and its
 *   summary; hovering or focusing it swaps the time for Preview (an icon) and a `⋯`
 *   holding "Restore…". They were two labelled buttons on every entry, and the newest
 *   commit offered a Restore that restores nothing, so it has none.
 * - **A strip that filters nothing is quiet.** With every kind on, the seven chips
 *   rest in the ordinary fill and differ from an off chip by their ink alone; only
 *   once the log is narrowed do the kinds still shown take the selected tint.
 */
export function ChangeLogDrawer({ open, onOpenChange, onPreview, onRestored }: Props) {
  const { primaryKbId, triggerGraphRefresh } = useKnowledge();
  // Read on every open, not once at mount: the drawer stays mounted, hidden,
  // for as long as the Knowledge view is, and a digest lands while it is shut.
  const { history, loading, error, restore } = useHistory(primaryKbId, open);
  const [activeKinds, setActiveKinds] = useState<Set<ChangeKind>>(new Set(ALL_KINDS));
  const [restoring, setRestoring] = useState<string | null>(null);
  const [entryToRestore, setEntryToRestore] = useState<HistoryEntry | null>(null);

  const filtered = useMemo(
    () => history.filter((h) => activeKinds.has(h.kind)),
    [history, activeKinds]
  );
  // The log is newest first. Restoring to the newest commit restores the state the base is
  // already in, so it is not offered, whatever the kind filter hides.
  const headSha = history[0]?.commit_sha;
  const allKindsOn = activeKinds.size === ALL_KINDS.length;

  function menuFor(entry: HistoryEntry): RowActionItem[] {
    if (entry.commit_sha === headSha) return [];
    return [
      {
        label: knowledgeCopy.drawers.restore,
        action: 'restore',
        icon: RotateCcw,
        disabled: restoring !== null,
        onSelect: () => setEntryToRestore(entry),
      },
    ];
  }

  function toggleKind(k: ChangeKind) {
    setActiveKinds((prev) => {
      const next = new Set(prev);
      if (next.has(k)) next.delete(k);
      else next.add(k);
      return next;
    });
  }

  async function confirmRestore() {
    const entry = entryToRestore;
    if (!entry || restoring) return;
    setRestoring(entry.commit_sha);
    try {
      await restore(entry.commit_sha);
      triggerGraphRefresh();
      onRestored();
    } catch (err) {
      toastError({
        title: 'Restore failed',
        msg: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setRestoring(null);
      setEntryToRestore(null);
    }
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        side="right"
        // This drawer's header is a bare title on the pane band — there is no
        // explanatory line on screen to link, so it takes Radix's own explicit
        // opt-out. Without it Radix leaves `aria-describedby` pointing at an id
        // nothing claims and warns on every open. See `ui/sheet.tsx` for why the
        // choice cannot be defaulted in the primitive.
        aria-describedby={undefined}
        className="br-knowledge-drawer flex w-knowledge-rail-detail flex-col gap-0 p-0 sm:max-w-knowledge-rail-detail"
      >
        {/* Crew's pane header (spec 3.12): 44px, `bg-sidebar`, a `text-label`
            title and a ghost round close. */}
        <KnowledgePaneHeader
          sheet
          closeLabel={knowledgeCopy.drawers.closeChangeLog}
          title={
            <SheetTitle className="min-w-0 truncate text-label">
              {knowledgeCopy.drawers.changeLog}
            </SheetTitle>
          }
        />

        <div className="flex flex-none flex-wrap gap-2 border-b border-border-subtle px-4 py-2">
          {ALL_KINDS.map((k) => {
            const on = activeKinds.has(k);
            return (
              <Badge
                key={k}
                variant="chip"
                asChild
                className={
                  on
                    ? `${allKindsOn ? '' : 'tint-selected '}tint-interactive text-text-default`
                    : 'tint-interactive text-text-muted'
                }
              >
                <button type="button" aria-pressed={on} onClick={() => toggleKind(k)}>
                  {knowledgeCopy.changeKind[k]}
                </button>
              </Badge>
            );
          })}
        </div>

        <div className="br-rows-flat min-h-0 flex-1 overflow-y-auto px-2 py-1">
          {loading && (
            <EmptyState
              compact
              icon={History}
              title="Loading history"
              description="Reading this knowledge base's commits."
            />
          )}
          {error && (
            <EmptyState
              compact
              icon={AlertCircle}
              title="Could not load the history"
              description={error}
            />
          )}
          {!loading && !error && filtered.length === 0 && (
            <EmptyState
              compact
              icon={History}
              title="No changes yet"
              description="Digesting a source records a commit here."
            />
          )}
          {!loading &&
            !error &&
            filtered.map((entry) => (
              <div
                key={entry.commit_sha}
                className="biorouter-list-row flex flex-col gap-1 px-2 py-3"
              >
                {/* No commit id on the row (principle 10: ids stay off everyday
                    rows). Previewing a commit names it in the graph's banner. */}
                <div className="flex items-center gap-2">
                  <ChangeKindChip kind={entry.kind} />
                  <RowActions
                    className="ml-auto"
                    size="sm"
                    meta={entryTime(entry.timestamp)}
                    primary={
                      <IconAction
                        icon={Eye}
                        size="sm"
                        label={knowledgeCopy.drawers.preview}
                        onSelect={() => onPreview(entry.commit_sha)}
                      />
                    }
                    menu={menuFor(entry)}
                  />
                </div>
                <div className="text-body text-text-default">{entry.summary}</div>
              </div>
            ))}
        </div>
      </SheetContent>
      <ConfirmationModal
        isOpen={entryToRestore !== null}
        title="Restore knowledge base?"
        message={`Restore to ${entryToRestore?.commit_sha.slice(0, 7) ?? ''}? A new revert commit will be created.`}
        confirmLabel="Restore"
        cancelLabel="Cancel"
        isSubmitting={restoring !== null}
        onConfirm={() => void confirmRestore()}
        onCancel={() => setEntryToRestore(null)}
      />
    </Sheet>
  );
}
