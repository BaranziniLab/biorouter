import { deleteConversation } from '../../utils/deleteConversation';
import React, {
  useEffect,
  useLayoutEffect,
  useState,
  useRef,
  useCallback,
  useMemo,
  startTransition,
} from 'react';
import {
  MessageSquareText,
  Target,
  AlertCircle,
  ChevronDown,
  Pencil,
  Upload,
  Puzzle,
  MoreHorizontal,
} from '../icons/app-icons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { SUBAGENT_STATUS_GLYPHS } from '../subagent/subagentStatus';
import { isDecisionProvider } from '../decisions/decisionWire';
import { useNavigate } from 'react-router-dom';
import { toastError, toastSuccess } from '../../toasts';
import { useCommandSlot } from '../../shortcuts/commandSlots';
import { ContextMenu, ContextMenuTrigger } from '../ui/context-menu';
import { DropdownMenu, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { IconAction } from '../ui/row-actions';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { ScrollArea, type ScrollAreaHandle } from '../ui/scroll-area';
import { Spinner } from '../ui/spinner';
import { FilterInput } from '../ui/filter-input';
import { uiCopy } from '../ui/copy';
import { isContextMenuKey, openContextMenuFromKeyboard } from '../ui/keyboardContextMenu';
import { billedSessionTokenEstimate, formatBilledTokenEstimate } from '../../utils/billedTokens';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import {
  formatChatDay,
  formatChatTimestamp,
  groupSessionsByDate,
  type DateGroup,
} from '../../utils/dateUtils';
import {
  groupSessionsByParent,
  sortByActivity,
  splitNestedRuns,
  withoutSubagents,
} from './sessionGrouping';
import {
  ChatRowContextMenuContent,
  ChatRowDropdownMenuContent,
  type ChatRowMenuHandlers,
} from '../chats/ChatRowContextMenu';
import { ACP_CHATS, acpGroupLabel, groupAcpChats, useAcpExpansion } from '../chats/acpGroups';
import { chatRowCopy } from '../chats/copy';
import { returnFocusAfterKeyClose } from '../chats/menuFocusReturn';
import { Skeleton } from '../ui/skeleton';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { ImportSessionModal } from './ImportSessionModal';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { useSurfaceTriggerHint } from '../ui/surfaceTriggerHint';
import { Badge } from '../ui/badge';
import { importSession, Session, ExtensionConfig, ExtensionData } from '../../api';
import { extensionDisplayName } from '../settings/extensions/extensionDisplayName';
import { ReadableContent } from '../Layout/ReadableContent';
import { PageHeader, PageHeaderAction } from '../Layout/PageHeader';
import { ModalShell } from '../ModalShell';
import { EmptyState } from '../ui/empty-state';
import { ChatKindIcon } from '../chats/ChatKindIcon';
import { chatKindOf } from '../chats/chatKind';
import { DeclassifySessionDialog } from './DeclassifySessionDialog';
import { DECLASSIFY_NEEDS_HOST_REASON, declassifyBrowserReason } from './declassifyOnBrowser';
import {
  getCachedSessionList,
  notifySessionListChanged,
  refreshSessionListHead,
  subscribeSessionList,
  updateCachedSessionList,
} from '../../utils/sessionListCache';
import {
  renameSessionOptimistically,
  SESSION_NAME_MAX_LENGTH,
  subscribeSessionNameChanges,
} from '../../utils/sessionNameSync';
import { chatDateBucket } from '../../utils/chatDateBuckets';
import { exportConversation } from '../../utils/exportConversation';
import { useDiverge } from '../../hooks/useDiverge';
import {
  decisionCountOf,
  historyRowTitle,
  runModelFullName,
  runModelName,
  subagentRoleOf,
  subagentOutcomeOf,
  type SubagentOutcome,
  type SubagentOutcomeStatus,
} from './historyRow';
import { folderName, homeFolder, tildePath } from '../../utils/folderPath';
import {
  applyHeldHistory,
  holdHistory,
  liftHeldRow,
  pendingOwnMoves,
  type HeldHistory,
  type PendingOwnMove,
} from './historyHold';
import {
  findHistoryRow,
  focusedNestedRunId,
  refocusHistoryRow,
  scrollHistoryRowIntoView,
} from './historyReveal';
import {
  BILLED_TOKENS_EXACT,
  BILLED_TOKENS_LOWER_BOUND,
  BILLED_TOKENS_STAT,
  CANCEL,
  CHAT_DELETED,
  CHAT_IMPORTED,
  EXTENSIONS_STAT,
  DECISION_CALLS_HINT,
  decisionCallsLabel,
  HISTORY_EMPTY,
  HISTORY_EMPTY_TITLE,
  HISTORY_INFO,
  HISTORY_LOAD_ERROR,
  HISTORY_LOAD_ERROR_TITLE,
  HISTORY_NO_MATCH,
  HISTORY_NO_MATCH_TITLE,
  HISTORY_TITLE,
  IMPORT_CHAT,
  LOADING_HISTORY,
  LOADING_MORE_CHATS,
  MAKE_CHAT_PUBLIC,
  MESSAGES_STAT,
  MORE_ACTIONS,
  RENAME,
  RENAME_PLACEHOLDER,
  RENAME_TITLE,
  RUN_STATUS_DETAILS,
  RUN_STATUS_STAT,
  RUN_STATUS_WORDS,
  SAVE,
  SHOW_MORE_ACP_CHATS,
  SHOW_SUBAGENT_RUNS,
  START_A_CHAT,
  TRY_AGAIN,
  branchedFrom,
  historySearchPlaceholder,
  moreActionsLabel,
  openChatLabel,
  renameLabel,
  runModelTooltip,
  runsFromLabel,
  showMoreRuns,
} from './copy';
import './history.css';

function getSessionExtensionNames(extensionData: ExtensionData): string[] {
  try {
    const enabledExtensionData = extensionData?.['enabled_extensions.v0'] as
      | { extensions?: ExtensionConfig[] }
      | undefined;
    if (!enabledExtensionData?.extensions) return [];

    // The entry, not its name: an installed one (stdio, http) is then never renamed as a bundled
    // capability. Not `.map(extensionDisplayName)`, whose index would land in `registry`.
    return enabledExtensionData.extensions.map((ext) => extensionDisplayName(ext));
  } catch {
    return [];
  }
}

/**
 * Rename a chat from History. Saving goes through `renameSessionOptimistically`,
 * the one rename path every surface shares: the new name shows everywhere at
 * once (the cache this list reads patches itself on the name channel), a
 * refusal puts the old name back with the daemon's own sentence in a toast, and
 * there is no success toast, because the row is the confirmation.
 */
function RenameChatDialog({ session, onClose }: { session: Session; onClose: () => void }) {
  const [name, setName] = useState(session.name);

  const save = () => {
    const previous = { name: session.name, userSetName: Boolean(session.user_set_name) };
    onClose();
    void renameSessionOptimistically(session.id, name, previous);
  };

  return (
    <ModalShell
      open
      onOpenChange={(open) => !open && onClose()}
      size="md"
      purpose="form"
      title={RENAME_TITLE}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {CANCEL}
          </Button>
          <Button onClick={save} disabled={!name.trim()}>
            {SAVE}
          </Button>
        </>
      }
    >
      <Input
        aria-label={RENAME_PLACEHOLDER}
        placeholder={RENAME_PLACEHOLDER}
        value={name}
        maxLength={SESSION_NAME_MAX_LENGTH}
        autoFocus
        onFocus={(event) => event.currentTarget.select()}
        onChange={(event) => setName(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && !event.nativeEvent.isComposing && name.trim()) save();
        }}
      />
    </ModalShell>
  );
}

// Debounce hook for the filter
function useDebounce<T>(value: T, delay: number): T {
  const [debouncedValue, setDebouncedValue] = useState<T>(value);

  useEffect(() => {
    const handler = setTimeout(() => {
      setDebouncedValue(value);
    }, delay);

    return () => {
      window.clearTimeout(handler);
    };
  }, [value, delay]);

  return debouncedValue;
}

interface SessionListViewProps {
  onSelectSession: (sessionId: string) => void;
}

const HISTORY_LOADING_GROUPS = [5, 4];
const HISTORY_LOADING_TITLE_WIDTHS = ['w-3/4', 'w-2/3', 'w-4/5', 'w-1/2'];
const INITIAL_VISIBLE_SESSIONS = 16;
const VISIBLE_SESSION_BATCH = 20;
/**
 * How long a warm open waits for the fresh page before it shows the skeleton:
 * Crew's skeleton delay, so a fast answer lands with no skeleton flash at all.
 */
export const HISTORY_SKELETON_DELAY_MS = 150;
/** Filtering is local and cheap; the delay only keeps a fast typist's list from flickering. */
const FILTER_DEBOUNCE_MS = 150;

function HistoryLoading() {
  let rowIndex = 0;

  return (
    <div role="status" aria-label={LOADING_HISTORY} className="flex flex-col">
      <span className="sr-only">{LOADING_HISTORY}</span>
      {HISTORY_LOADING_GROUPS.map((rowCount, groupIndex) => (
        <div key={groupIndex} aria-hidden="true">
          <div className="br-history-bucket">
            <Skeleton
              className="biorouter-history-loading-cell h-3 w-16 rounded-inner bg-background-medium"
              style={{ animationDelay: `${-groupIndex * 180}ms` }}
            />
          </div>
          <div className="session-grid biorouter-list-shell br-rows-flat overflow-hidden">
            {Array.from({ length: rowCount }, (_, index) => {
              const currentRow = rowIndex++;
              const delay = -((currentRow * 95) % 1100);

              return (
                <div
                  key={index}
                  data-testid="history-loading-row"
                  className="biorouter-list-row br-history-row pointer-events-none"
                >
                  {/* The row's own shape: the 16px glyph slot, a title line and a
                      meta line at the real lines' heights, then the stats. The
                      skeleton replaces the rows without moving them. */}
                  <Skeleton
                    className="biorouter-history-loading-cell h-4 w-4 flex-none rounded-inner bg-background-medium"
                    style={{ animationDelay: `${delay}ms` }}
                  />
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <div className="flex h-5 items-center">
                      <Skeleton
                        className={`biorouter-history-loading-cell h-3.5 ${HISTORY_LOADING_TITLE_WIDTHS[currentRow % HISTORY_LOADING_TITLE_WIDTHS.length]} rounded-inner bg-background-medium`}
                        style={{ animationDelay: `${delay}ms` }}
                      />
                    </div>
                    <div className="flex h-4 items-center">
                      <Skeleton
                        className="biorouter-history-loading-cell h-3 w-32 rounded-inner bg-background-medium"
                        style={{ animationDelay: `${delay - 70}ms` }}
                      />
                    </div>
                  </div>
                  <Skeleton
                    className="biorouter-history-loading-cell h-3 w-14 rounded-inner bg-background-medium"
                    style={{ animationDelay: `${delay - 210}ms` }}
                  />
                </div>
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}

/**
 * One cell of a History row's stats: the figure, then a 16px glyph 4px after it
 * on the cell's right edge, and for the screen reader "Messages: 6". The glyph
 * comes AFTER the figure so that it, a fixed 16px, is what touches the column's
 * edge: every glyph then sits at the same x down the list and every figure ends
 * at the same x, whatever its digit count. Before the figure, the glyph moved
 * with the figure's width and the glyphs did not form columns (vision V1-R6-2).
 * The cell's width is the column's (`history.css`), so this never sizes itself
 * to its content.
 *
 * `detail` is what a sighted person gets from the hover tooltip and a screen
 * reader would otherwise miss (the extensions' names, the lower-bound caveat on
 * a token figure), appended to the cell's spoken text.
 */
function HistoryStat({
  icon: Icon,
  label,
  value,
  detail,
  tooltip,
  tooltipClassName,
}: {
  icon: React.ComponentType<{ className?: string; 'aria-hidden'?: boolean | 'true' }>;
  label: string;
  value: string | number;
  detail?: string;
  tooltip?: string;
  tooltipClassName?: string;
}) {
  const cell = (
    <span className="br-history-stat">
      <span className="sr-only">{label}: </span>
      <span className="whitespace-nowrap">{value}</span>
      {detail ? <span className="sr-only"> ({detail})</span> : null}
      <Icon className="size-4 shrink-0" aria-hidden="true" />
    </span>
  );
  if (!tooltip) return cell;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{cell}</TooltipTrigger>
      <TooltipContent side="top" className={tooltipClassName}>
        {tooltip}
      </TooltipContent>
    </Tooltip>
  );
}

/**
 * Each end a run can record, drawn by SHAPE (a check, a question, a warning triangle, a dashed
 * ring), so the four read apart in the row's one muted ink and in forced colours, and none of them
 * needs a tint to be told from the others.
 */
const RUN_STATUS_GLYPHS: Record<
  SubagentOutcomeStatus,
  React.ComponentType<{ className?: string; 'aria-hidden'?: boolean | 'true' }>
> = {
  // The one status map the chat summary's roster reads too (C-1): a stopped run
  // wears the stop shape, never the dashed ring that means "running".
  completed: SUBAGENT_STATUS_GLYPHS.completed,
  blocked: SUBAGENT_STATUS_GLYPHS.blocked,
  failed: SUBAGENT_STATUS_GLYPHS.failed,
  incomplete: SUBAGENT_STATUS_GLYPHS.incomplete,
};

/** The decision-model mark beside a chat's decision count. */
const DecisionMark = ENTITY_ICONS.decision;

/** A run's own line can be a paragraph; the tooltip and the spoken text keep its start. */
const RUN_RESULT_LINE_MAX = 160;

/**
 * A nested run's third stat cell: how it ended, from its outcome record (`subagentOutcomeOf`).
 * It sits in the extensions column of a top-level row, so the three tracks stay three and the
 * runs' figures line up with each other. The glyph sits on the column's right edge, where every
 * other stat glyph sits; the word is spoken ("Run status: Completed") and is the tooltip's first
 * word, followed by the run's own line (its summary, error or question) when it left one.
 */
function RunStatus({ outcome }: { outcome: SubagentOutcome }) {
  const Icon = RUN_STATUS_GLYPHS[outcome.status];
  const word = RUN_STATUS_WORDS[outcome.status];
  const line = outcome.resultLine;
  const detail = line
    ? line.length > RUN_RESULT_LINE_MAX
      ? `${line.slice(0, RUN_RESULT_LINE_MAX - 1).trimEnd()}…`
      : line
    : RUN_STATUS_DETAILS[outcome.status];
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="br-history-stat br-history-run-status" data-run-status={outcome.status}>
          <span className="sr-only">
            {RUN_STATUS_STAT}: {word}
          </span>
          {line ? <span className="sr-only"> ({detail})</span> : null}
          <Icon className="size-4 shrink-0" aria-hidden="true" />
        </span>
      </TooltipTrigger>
      <TooltipContent side="top" className="max-w-xs">
        {word}. {detail}
      </TooltipContent>
    </Tooltip>
  );
}

interface HistoryRowProps {
  session: Session;
  onSelectSession: (sessionId: string) => void;
  /** id → name, so a diverged row can name its lineage parent. */
  sessionNameById: Map<string, string>;
  onRename: (session: Session) => void;
  /** `control`: the menu Delete was chosen in, the row's right-click menu or its `⋯`. */
  onDelete: (session: Session, control: 'row' | 'more') => void;
  onExport: (session: Session) => void;
  onDiverge: (session: Session) => void;
  onDeclassify: (session: Session) => void;
  /**
   * A subagent run drawn inside its parent's block (`.br-history-children`), never an orphan,
   * which keeps the top-level shape. The row reads as subordinate: one line at the 40px floor
   * (a 13px title, then the time and the model it ran on), no folder (it is the parent's), the
   * run's status in place of the extensions cell, and 28px actions. `data-depth="1"` is what
   * `history.css` keys on.
   */
  nested?: boolean;
}

/**
 * One History row: the kind glyph and title, one muted line under it, the stats
 * as fixed columns, then Rename and `⋯` revealed on hover or focus. A nested run
 * (`nested`) folds the muted line onto the title's line.
 *
 * ⚠ **Module scope, and it has to stay there.** Declared inside the list's body
 * it was a new component type on every render, so every refetch, cross-fade or
 * keystroke unmounted every row: its DOM node, its focus and any menu it had
 * open. Everything it needs is a prop, so the type is stable for the module's
 * life.
 */
const HistoryRow = React.memo(function HistoryRow({
  session,
  onSelectSession,
  sessionNameById,
  onRename,
  onDelete,
  onExport,
  onDiverge,
  onDeclassify,
  nested = false,
}: HistoryRowProps) {
  /**
   * Is this page served to a browser, where declassification cannot work (SD-8)?
   * Read from the DOM marker `renderer.tsx` stamps, not held as state: the
   * surface cannot change while the renderer runs, and a state hook would add a
   * render in which the item is still offered.
   */
  const declassifyOnHost = declassifyBrowserReason();
  const [menuOpen, setMenuOpen] = useState(false);
  // "More actions" names the `⋯` on a hover and never comes back over its open menu (H2), the
  // rule `RowActions` keeps; this row draws its own cluster because its menu is the shared chat
  // row menu, not a list of items.
  const moreHint = useSurfaceTriggerHint(menuOpen);

  const open = useCallback(() => onSelectSession(session.id), [onSelectSession, session.id]);

  /**
   * The row's menu: the shared items (Rename · open in a tab or window · Diverge ·
   * Export… · Copy chat ID · Delete chat…), drawn by the same two components the
   * sidebar and the tab strip draw (`chats/ChatRowContextMenu`), plus "Make this
   * chat public" on a private row only (issue #56 §12.1: History's row and the
   * session page are the only two places it is offered). "Open in new tab" is the
   * row's own click, so the two can never disagree about what it does. A subagent
   * run is machinery, not a chat to branch, and an empty chat has nothing to
   * branch from, so neither offers Diverge.
   *
   * On a browser-served page that item can never work (SD-8), so it carries its
   * refusal as a `note` the menu draws above it: visible, never hover-only, and
   * not a `title=` (the global tooltip enhancer would make the sentence the
   * item's accessible NAME).
   */
  const target = useMemo(
    () => ({ sessionId: session.id, workingDir: session.working_dir, openInNewTab: open }),
    [session.id, session.working_dir, open]
  );
  const handlers = useMemo<ChatRowMenuHandlers>(() => {
    // The sidebar's rule (`canDivergeChat`), spelled from the same resolver, so
    // the two surfaces of one menu cannot disagree about which chats branch.
    const canDiverge = chatKindOf(session) !== 'subagent' && session.message_count > 0;
    return {
      onRename: () => onRename(session),
      onDiverge: canDiverge ? () => onDiverge(session) : undefined,
      onExport: () => onExport(session),
      onDelete: () => onDelete(session, 'row'),
      extraItems:
        session.privacy_tier === 'private'
          ? [
              {
                key: 'declassify',
                label: MAKE_CHAT_PUBLIC,
                action: 'publicity',
                disabled: declassifyOnHost !== null,
                note: declassifyOnHost !== null ? DECLASSIFY_NEEDS_HOST_REASON : undefined,
                noteTestId: 'declassify-browser-note',
                onSelect: () => {
                  if (declassifyOnHost === null) onDeclassify(session);
                },
              },
            ]
          : [],
    };
  }, [session, onRename, onDiverge, onExport, onDelete, onDeclassify, declassifyOnHost]);
  // The `⋯` menu's Delete says so, so the dialog it opens can give focus back to the `⋯`
  // (V1-R8-1); every other item is the same.
  const moreHandlers = useMemo<ChatRowMenuHandlers>(
    () => ({ ...handlers, onDelete: () => onDelete(session, 'more') }),
    [handlers, onDelete, session]
  );

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const target = event.target;
    // A key pressed inside an open menu (portalled, but still a React child) is the menu's.
    if (target instanceof Element && target.closest('[data-radix-menu-content]')) return;
    if (isContextMenuKey(event)) {
      // macOS sends no `contextmenu` for Shift+F10 or the Menu key, so the row
      // dispatches the one a right-click would (ui/keyboardContextMenu.ts).
      event.preventDefault();
      openContextMenuFromKeyboard(
        event.currentTarget,
        target instanceof Element ? target : undefined
      );
      return;
    }
    if (event.key === 'F2' && !event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      onRename(session);
    }
  };

  // A decision chat's model reads the chat and calls no tools, so the extensions
  // its session row happens to carry are not something it used (B-3).
  const decisionChat = isDecisionProvider(session.provider_name);
  const extensionNames = useMemo(
    () => (nested || decisionChat ? [] : getSessionExtensionNames(session.extension_data)),
    [nested, decisionChat, session.extension_data]
  );
  const outcome = useMemo(
    () => (nested ? subagentOutcomeOf(session.extension_data) : null),
    [nested, session.extension_data]
  );
  const modelName = nested ? runModelName(session) : null;
  const modelFullName = nested ? runModelFullName(session) : null;
  const role = nested ? subagentRoleOf(session.extension_data) : null;
  const actionSize = nested ? 'sm' : 'default';
  const billedTokenEstimate = billedSessionTokenEstimate(session);
  // A top-level chat's decision calls are ONE count on its row; a run's never show.
  const decisionCount = nested ? 0 : decisionCountOf(session);
  // Named and written as the sidebar's folder groups and the composer's folder chip write it
  // (utils/folderPath.ts): `~` for the home folder, `Crew` for the Crew task folder, else the
  // folder's own name; the whole location `~/Desktop/BioRouter`, absolute outside home.
  const home = homeFolder();
  const folder = session.working_dir ? folderName(session.working_dir, home) : '';
  const sessionTitle = historyRowTitle(session);
  // A run leads with the role its parent gave it; the task-derived name stays in the
  // tooltip and in the accessible name, so nothing is lost to a short label.
  const title = role ?? sessionTitle;
  const parentName = session.diverged_from
    ? (sessionNameById.get(session.diverged_from) ?? session.diverged_from)
    : null;

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          className="biorouter-list-row br-history-row session-item"
          data-session-id={session.id}
          // A row whose menu is open keeps the hover ground (`history.css`): the pointer
          // is over the menu, and the modal menu removes `:hover`, so without it the row
          // being acted on is unmarked. The right-click menu says so through the row's
          // own `data-state` (Radix puts it on the trigger); the `⋯` menu through this.
          data-menu-open={menuOpen || undefined}
          data-depth={nested ? 1 : undefined}
          onKeyDown={handleKeyDown}
        >
          {/* The glyph says what the chat is and whether it is private; the
              same resolver every chat row in the app draws from. */}
          <ChatKindIcon
            session={session}
            tier={session.privacy_tier}
            className="h-4 w-4"
            explained
          />

          <button
            type="button"
            onClick={open}
            className="br-history-row-open"
            aria-label={openChatLabel(role ? `${role}: ${sessionTitle}` : title)}
          >
            {/* The kind is the glyph's to say, once (V1-R2-10): a sub-agent run has no
                "Subagent" badge and no "Subagent:" in its title, and an app chat reads as
                the app's name, not `app:<id>`. The glyph carries the kind in its
                accessible name. */}
            {nested ? (
              <span
                className="br-history-row-title truncate"
                title={role ? sessionTitle : undefined}
              >
                {title}
              </span>
            ) : (
              <span className="flex min-w-0 items-center gap-2">
                <span className="text-label truncate">{title}</span>
              </span>
            )}
            {/* One muted line: when, then where (by name; the path is in the
                tooltip and in the filter, never on the row). A diverged chat
                says what it branched from instead of where it ran, in words
                only: the row's kind glyph already draws the branch, and a
                second, different branch glyph on the same row read as two
                things (vision V1-L6). A nested run says when, then the model
                it ran on, on the title's own line: where it ran is its
                parent's folder, and the model is what tells two runs apart. */}
            <span className="br-history-row-meta text-supporting text-text-muted">
              {/* "3:39 PM" today, "Sep 5" this year, "Sep 5, 2025" before;
                  the bucket heading names the period and the tooltip holds the
                  full stamp. */}
              <Tooltip>
                <TooltipTrigger asChild>
                  <time
                    className="shrink-0 whitespace-nowrap tabular-nums"
                    dateTime={session.updated_at}
                  >
                    {formatChatDay(session.updated_at)}
                  </time>
                </TooltipTrigger>
                <TooltipContent side="bottom" align="start">
                  {formatChatTimestamp(session.updated_at)}
                </TooltipContent>
              </Tooltip>
              {nested ? (
                modelName ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Badge className="br-history-run-model" data-run-model="">
                        <span className="truncate">{modelName}</span>
                      </Badge>
                    </TooltipTrigger>
                    <TooltipContent side="bottom" align="start">
                      {runModelTooltip(modelFullName ?? modelName, session.provider_name)}
                    </TooltipContent>
                  </Tooltip>
                ) : null
              ) : parentName ? (
                <span className="flex min-w-0 items-center gap-1">
                  <span aria-hidden="true">·</span>
                  <span className="truncate">{branchedFrom(parentName)}</span>
                </span>
              ) : folder ? (
                <span className="flex min-w-0 items-center gap-1">
                  <span aria-hidden="true">·</span>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <span className="truncate" data-working-dir={session.working_dir}>
                        {folder}
                      </span>
                    </TooltipTrigger>
                    {/* The whole location, only in a tooltip: in the tooltip's own sans and
                        from `~`, as the sidebar's chat hover card writes it. */}
                    <TooltipContent side="bottom" align="start">
                      {tildePath(session.working_dir, home)}
                    </TooltipContent>
                  </Tooltip>
                </span>
              ) : null}
              {decisionCount > 0 ? (
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span className="br-history-decisions" data-decision-count={decisionCount}>
                      <span aria-hidden="true">·</span>
                      <DecisionMark className="br-history-decisions__glyph" aria-hidden="true" />
                      <span aria-hidden="true">{decisionCount.toLocaleString()}</span>
                      <span className="sr-only">{decisionCallsLabel(decisionCount)}</span>
                    </span>
                  </TooltipTrigger>
                  <TooltipContent side="bottom" align="start">
                    {decisionCallsLabel(decisionCount)}. {DECISION_CALLS_HINT}
                  </TooltipContent>
                </Tooltip>
              ) : null}
            </span>
          </button>

          {/* The stats are three fixed columns, the same in every row: sans and
              tabular, each glyph on its column's right edge with its figure
              just before it. A row with no token figure or no extensions
              leaves its cell empty rather than letting the others slide, so
              the columns read straight down the list. */}
          <div className="br-history-row-stats text-supporting text-text-muted tabular-nums">
            <HistoryStat
              icon={MessageSquareText}
              label={MESSAGES_STAT}
              value={session.message_count}
            />
            {billedTokenEstimate ? (
              <HistoryStat
                icon={Target}
                label={BILLED_TOKENS_STAT}
                value={formatBilledTokenEstimate(billedTokenEstimate)}
                detail={billedTokenEstimate.lowerBound ? BILLED_TOKENS_LOWER_BOUND : undefined}
                tooltip={
                  billedTokenEstimate.lowerBound ? BILLED_TOKENS_LOWER_BOUND : BILLED_TOKENS_EXACT
                }
              />
            ) : (
              <span aria-hidden="true" />
            )}
            {/* A nested run's third cell is how it ended, not its extensions: the
                three tracks stay, so the runs' columns line up with each other. */}
            {nested ? (
              outcome ? (
                <RunStatus outcome={outcome} />
              ) : (
                <span aria-hidden="true" />
              )
            ) : extensionNames.length > 0 ? (
              <HistoryStat
                icon={Puzzle}
                label={EXTENSIONS_STAT}
                value={extensionNames.length}
                detail={extensionNames.join(', ')}
                tooltip={extensionNames.join(', ')}
                tooltipClassName="max-w-xs"
              />
            ) : (
              <span aria-hidden="true" />
            )}
          </div>

          {/* One action and `⋯`, the shared row-actions cluster: revealed on hover,
              on focus within the row and while the menu is open, and always shown
              on a touch screen. Only the opacity changes, so both stay in the tab
              order. Everything else, Delete included, is behind `⋯`. */}
          <div className="br-row-actions-slot" data-slot="row-actions-slot">
            <div
              className="br-row-actions"
              data-slot="row-actions"
              data-state={menuOpen ? 'open' : 'closed'}
            >
              <IconAction
                icon={Pencil}
                label={renameLabel(title)}
                tooltip={RENAME}
                size={actionSize}
                onSelect={() => onRename(session)}
              />
              <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
                <Tooltip {...moreHint.tooltip}>
                  <TooltipTrigger asChild {...moreHint.trigger}>
                    <DropdownMenuTrigger asChild>
                      <Button
                        type="button"
                        variant="ghost"
                        shape="round"
                        size={actionSize}
                        aria-label={moreActionsLabel(title)}
                        data-row-action=""
                        // Holds the kept step while its menu is open (main.css).
                        className="br-surface-trigger"
                        onClick={(event) => event.stopPropagation()}
                      >
                        <MoreHorizontal aria-hidden="true" />
                      </Button>
                    </DropdownMenuTrigger>
                  </TooltipTrigger>
                  <TooltipContent side="top">{MORE_ACTIONS}</TooltipContent>
                </Tooltip>
                <ChatRowDropdownMenuContent target={target} {...moreHandlers} />
              </DropdownMenu>
            </div>
          </div>
        </div>
      </ContextMenuTrigger>
      <ChatRowContextMenuContent target={target} {...handlers} />
    </ContextMenu>
  );
});

// The stored name AND the title the row shows: "living news" finds the chat drawn as
// "Living news router" (stored `app:living-news-router`), and "subagent" still finds a run
// whose row no longer says it. The folder likewise, as stored and as its tooltip writes it, so
// "~/desktop" finds what the tooltip calls `~/Desktop`.
function matchesFilter(session: Session, needle: string): boolean {
  return (
    (session.acp &&
      `${ACP_CHATS} ${acpGroupLabel(session)} ${session.name}`.toLowerCase().includes(needle)) ||
    session.name.toLowerCase().includes(needle) ||
    historyRowTitle(session).toLowerCase().includes(needle) ||
    (subagentRoleOf(session.extension_data)?.toLowerCase().includes(needle) ?? false) ||
    session.id.toLowerCase().includes(needle) ||
    session.working_dir.toLowerCase().includes(needle) ||
    tildePath(session.working_dir, homeFolder()).toLowerCase().includes(needle)
  );
}

function AcpDisclosure({
  label,
  count,
  expanded,
  onToggle,
  nested = false,
  children,
}: {
  label: string;
  count: number;
  expanded: boolean;
  onToggle: () => void;
  nested?: boolean;
  children: React.ReactNode;
}) {
  const id = React.useId();
  const Heading = nested ? 'h3' : 'h2';
  return (
    <section>
      <Heading className={nested ? 'pl-5' : undefined}>
        <Button
          type="button"
          variant="ghost"
          className="w-full justify-start text-supporting text-text-muted"
          aria-label={`${label} ${count}`}
          aria-expanded={expanded}
          aria-controls={id}
          onClick={onToggle}
        >
          <ChevronDown className={expanded ? undefined : '-rotate-90'} aria-hidden="true" />
          <bdi className="truncate">{label}</bdi>
          <span className="text-text-subtle">{count}</span>
        </Button>
      </Heading>
      <div id={id} hidden={!expanded}>
        {expanded && children}
      </div>
    </section>
  );
}

const SessionListView: React.FC<SessionListViewProps> = React.memo(({ onSelectSession }) => {
  const initialSessions = useRef(getCachedSessionList()).current;
  const navigate = useNavigate();
  const { diverge } = useDiverge();
  // ⚠ The cached list is NOT painted on open. It is only as fresh as the last
  // membership change, and a turn in another tab or window, or a rename from
  // the terminal, moves a chat's `updated_at` without one, so a cached paint can
  // show an older order that the first fresh page then re-sorts in front of the
  // reader. (A rename made in this app moves the cached row itself, through
  // the name channel's `activityAt`; opening a chat moves nothing since R-30.
  // Before R-30, opening chats alone sent three of them into Today and changed
  // the row under the pointer: vision V1-M8, principle 9.) Every open waits for
  // its first fresh page and appears at rest. A warm open shows nothing for
  // `HISTORY_SKELETON_DELAY_MS`, then the skeleton; a cold one shows the
  // skeleton at once; the cache is the fallback if the fetch fails.
  //
  // That page is the NEWEST rows of the listing (`refreshSessionListHead`), laid
  // over the cache, not every chat on the machine: the full read took 0.7 to 1 s
  // on a store of 5,542 to show sixteen rows (vision V1-R3-2), and a change to a
  // chat shows up among the newest, so the rows after the page can stay as the
  // cache has them. The page usually lands inside the skeleton delay.
  //
  // The list starts EMPTY, not as the cache. The cached rows were rendered here
  // under the hidden layer and never shown: sixteen rows of menus and tooltips
  // built, then built again when the page replaced them, and the request waited
  // behind the first build (120 ms before it left, 14 ms now, in the development
  // build on the machine this was measured on). A failed read puts the cache in
  // (`loadSessions`).
  const [sessions, setSessions] = useState<Session[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [showSkeleton, setShowSkeleton] = useState(initialSessions === null);
  const [showContent, setShowContent] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [visibleSessionCount, setVisibleSessionCount] = useState(INITIAL_VISIBLE_SESSIONS);

  const [visibleAcpCount, setVisibleAcpCount] = useState(INITIAL_VISIBLE_SESSIONS);
  const [acpTotal, setAcpTotal] = useState<number>();

  // BR-71: subagent transcripts are hidden by default — they are machinery,
  // not chats the person started. Turning this on refetches with
  // `include_subagents` and nests each run under the chat that spawned it.
  const [showSubagents, setShowSubagents] = useState(false);
  // Which read the rows in `sessions` answer: `include_subagents` true or false, `null` before the
  // first lands. The toggle changes at the press; the rows it asked for land a read later, and the
  // pointer hold must be taken from those rows, not from the ones before them (see `holdScope`).
  const [rowsReadWithSubagents, setRowsReadWithSubagents] = useState<boolean | null>(null);

  const [filter, setFilter] = useState('');
  const filterInputRef = useRef<HTMLInputElement>(null);
  // Search chats, from its key or the Go menu on any page: ready to type over what was there.
  useCommandSlot('search-history', () => {
    filterInputRef.current?.focus();
    filterInputRef.current?.select();
  });
  const debouncedFilter = useDebounce(filter.trim().toLowerCase(), FILTER_DEBOUNCE_MS);

  // `showSubagents` is this pane's state, but the session cache behind it is
  // module-global: a second History pane, or Home, can publish subagent rows
  // into it at any time. The toggle decides what is FETCHED; this decides what
  // this pane SHOWS, so the two never disagree on screen.
  const visibleSessions = useMemo(
    () => (showSubagents ? sessions : withoutSubagents(sessions)),
    [sessions, showSubagents]
  );

  // One order for the same data (V1-R2-8): the sidebar's, last activity newest first with
  // `id` ascending among chats that share a second. The daemon's list orders by
  // `updated_at` alone, so ties came back in scan order and a chat sat at one place here
  // and another in the sidebar.
  const orderedSessions = useMemo(() => sortByActivity(visibleSessions), [visibleSessions]);

  const filteredSessions = useMemo(
    () =>
      debouncedFilter
        ? orderedSessions.filter((session) => matchesFilter(session, debouncedFilter))
        : orderedSessions,
    [orderedSessions, debouncedFilter]
  );

  // Parent grouping runs BEFORE date bucketing. Buckets key on `updated_at`,
  // and a parent's advances every time it is resumed, so a subagent that ran
  // on an earlier day sits in another bucket; grouping within each bucket
  // would drop it back to top level, the orphaned row this feature removes.
  const parentGroups = useMemo(() => groupSessionsByParent(filteredSessions), [filteredSessions]);
  // Only top-level rows are dated and paginated; children ride with their
  // parent, so `visibleSessionCount` counts rendered parents, not raw rows.
  const liveTopLevelSessions = useMemo(() => parentGroups.map((g) => g.session), [parentGroups]);
  const liveChildrenByParentId = useMemo(() => {
    const map = new Map<string, Session[]>();
    for (const { session, children } of parentGroups) {
      if (children.length > 0) map.set(session.id, children);
    }
    return map;
  }, [parentGroups]);
  const liveDateGroups = useMemo<DateGroup[]>(
    () => groupSessionsByDate(liveTopLevelSessions),
    [liveTopLevelSessions]
  );

  // Principle 9: the list is live, and while the pointer is over it the rows
  // keep the order they had when it came in (`historyHold.ts`). A new filter or
  // the subagent toggle is the person's own change, not a live one, so it
  // starts a new hold rather than being withheld.
  //
  // ⚠ The toggle's change arrives in two steps, and the scope names both. A
  // filter's result is in the same render as the filter, but the toggle's rows
  // come a read later: a hold taken at the press held every parent with no runs,
  // so the runs the press asked for arrived as new runs under held parents, which
  // a hold keeps waiting, and none was drawn while the pointer rested on the list
  // (measured in the running app: 225 runs in the rows, none on screen).
  // `rowsReadWithSubagents` changes when those rows land, which takes the hold
  // again from them. Turning the toggle off needs no read to hide the runs
  // (`visibleSessions`), so `showSubagents` stays in the scope as well.
  // Independent head pages can cover different dates. The completed read
  // fills gaps between them and must be allowed to place those older rows.
  const holdScope = `${debouncedFilter}\u0000${showSubagents}\u0000${rowsReadWithSubagents}\u0000${acpTotal}`;
  const [pointerInside, setPointerInside] = useState(false);
  const [held, setHeld] = useState<{ scope: string; order: HeldHistory } | null>(null);
  // A person's own saved rename is the one move the hold lets through (R-30, ruling 16): they
  // just asked for it, and the sidebar has already moved the chat. It is lifted in the HELD
  // order when it is saved (`liftHeldRow`), and kept here until the live list reflects it, so a
  // hold taken in between (the `pointerenter` a closing dialog causes can land before the
  // list has caught up, V1-R6-1) lifts it too instead of freezing the order from before the
  // move.
  const ownMoves = useRef(new Map<string, PendingOwnMove>());
  const captureHold = useCallback(() => {
    let order = holdHistory(liveDateGroups, liveChildrenByParentId);
    for (const move of pendingOwnMoves(ownMoves.current, Date.now())) {
      order = liftHeldRow(order, move);
    }
    setHeld({ scope: holdScope, order });
  }, [holdScope, liveDateGroups, liveChildrenByParentId]);
  useEffect(
    () =>
      subscribeSessionNameChanges(({ sessionId, origin, activityAt }) => {
        // The person's rename once the daemon has saved it. The model's own rename of a chat
        // (`llm`), and a rollback (`sync`, no `activityAt`), are not theirs and still wait.
        if (origin !== 'user' || !activityAt) return;
        const stamp = Date.parse(activityAt);
        if (Number.isNaN(stamp)) return;
        const now = Date.now();
        const { key, label } = chatDateBucket(stamp, now);
        ownMoves.current.set(sessionId, { id: sessionId, key, label, activityAt, at: now });
        setHeld((current) =>
          current
            ? { ...current, order: liftHeldRow(current.order, { id: sessionId, key, label }) }
            : current
        );
      }),
    []
  );
  useEffect(() => {
    if (pointerInside && held && held.scope !== holdScope) captureHold();
  }, [pointerInside, held, holdScope, captureHold]);
  const arranged = useMemo(
    () =>
      pointerInside && held && held.scope === holdScope
        ? applyHeldHistory(held.order, liveDateGroups, liveChildrenByParentId)
        : { groups: liveDateGroups, children: liveChildrenByParentId },
    [pointerInside, held, holdScope, liveDateGroups, liveChildrenByParentId]
  );
  // Partition after nesting and the pointer hold so a delegated run follows its
  // parent, and a saved rename can lift a chat without changing its section.
  const { dateGroups, acpGroups, acpCount } = useMemo(() => {
    const acp: Session[] = [];
    const dateGroups: DateGroup[] = [];
    for (const group of arranged.groups) {
      const regular: Session[] = [];
      for (const session of group.sessions) {
        if (session.acp) acp.push(session);
        else regular.push(session);
      }
      if (regular.length) dateGroups.push({ ...group, sessions: regular });
    }
    return { dateGroups, acpGroups: groupAcpChats(acp), acpCount: acp.length };
  }, [arranged.groups]);
  const { isExpanded, toggle } = useAcpExpansion('history', debouncedFilter);
  const childrenByParentId = arranged.children;
  const topLevelCount = useMemo(
    () => dateGroups.reduce((count, group) => count + group.sessions.length, 0),
    [dateGroups]
  );

  const [renameTarget, setRenameTarget] = useState<Session | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<Session | null>(null);
  // Which control the Delete was asked from, so a dialog closed with a key gives focus back to it
  // (V1-R8-1): the row's open button for its right-click menu, the row's `⋯` for its own menu.
  const deleteAskedFrom = useRef<{ sessionId: string; control: 'row' | 'more' } | null>(null);
  const [showImportModal, setShowImportModal] = useState(false);
  // Issue #56 §12.1: declassification is attached to the History ROW. The
  // dialog is mounted here rather than inside a row so a row re-render can
  // never tear it down mid-interaction.
  const [declassifyTarget, setDeclassifyTarget] = useState<Session | null>(null);

  const { visibleAcpGroups, nextAcpId } = useMemo(() => {
    let remaining = debouncedFilter ? acpCount : visibleAcpCount;
    let nextAcpId: string | undefined;
    const visibleAcpGroups = acpGroups.flatMap((group) => {
      if (nextAcpId) return [];
      if (!isExpanded(group.key)) return [{ ...group, shown: [] }];
      const shown = group.sessions.slice(0, remaining);
      nextAcpId = group.sessions[shown.length]?.id;
      remaining -= shown.length;
      return shown.length ? [{ ...group, shown }] : [];
    });
    return { visibleAcpGroups, nextAcpId };
  }, [acpGroups, acpCount, visibleAcpCount, debouncedFilter, isExpanded]);

  const visibleDateGroups = useMemo(() => {
    let remainingSessions = visibleSessionCount;

    return dateGroups.flatMap((group) => {
      if (remainingSessions <= 0) return [];
      const groupSessions = group.sessions.slice(0, remainingSessions);
      remainingSessions -= groupSessions.length;
      return [{ ...group, sessions: groupSessions }];
    });
  }, [dateGroups, visibleSessionCount]);

  // id → name lookup so a diverged session can show its lineage parent's name.
  const sessionNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of sessions) map.set(s.id, s.name);
    return map;
  }, [sessions]);

  const handleScroll = useCallback(
    (target: HTMLDivElement) => {
      const { scrollTop, scrollHeight, clientHeight } = target;
      const threshold = 200;

      if (
        scrollHeight - scrollTop - clientHeight < threshold &&
        visibleSessionCount < topLevelCount
      ) {
        setVisibleSessionCount((previousCount) =>
          Math.min(previousCount + VISIBLE_SESSION_BATCH, topLevelCount)
        );
      }
    },
    [visibleSessionCount, topLevelCount]
  );

  // A filter shows every match at once, and follows the match count as it moves.
  useEffect(() => {
    if (debouncedFilter) setVisibleSessionCount(topLevelCount);
  }, [debouncedFilter, topLevelCount]);

  // Clearing the filter returns to the first page, and only that does. This used
  // to depend on the row count too, so deleting one chat, or a chat arriving
  // from another window, snapped a list scrolled to row 60 back to 16 rows and
  // threw the reader's place away: the rows moved under the pointer for a change
  // that touched none of them (principle 9).
  useEffect(() => {
    if (!debouncedFilter) setVisibleSessionCount(INITIAL_VISIBLE_SESSIONS);
  }, [debouncedFilter]);

  // A new query's results land at rest at the top. Kept where a scrolled list
  // left it, the first match sat under the sticky bucket label 2,000px down
  // (vision V1-L2). Layout, not passive: the reset happens before the results
  // paint, so they never show at the old offset first.
  const scrollAreaRef = useRef<ScrollAreaHandle>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const queryRendered = useRef(debouncedFilter);
  useLayoutEffect(() => {
    if (queryRendered.current === debouncedFilter) return;
    queryRendered.current = debouncedFilter;
    const viewport = scrollAreaRef.current?.viewportRef.current;
    if (viewport) viewport.scrollTop = 0;
  }, [debouncedFilter]);

  // The parents whose runs the person unfolded past the newest few ("Show N more runs"). Their
  // own choice, so it stands for as long as the pane does, and a hold never withholds it: what
  // unfolds is the runs the list is showing right now, the held ones while the pointer is here
  // (`historyHold.ts`), so a run that started meanwhile still waits.
  const [expandedParents, setExpandedParents] = useState<ReadonlySet<string>>(() => new Set());
  // When a Show more button disappears, give its focus to the first row revealed.
  const revealedRow = useRef<string | null>(null);
  const expandRuns = useCallback((parentId: string, firstHiddenRunId: string | undefined) => {
    revealedRow.current = firstHiddenRunId ?? null;
    setExpandedParents((current) => {
      if (current.has(parentId)) return current;
      const next = new Set(current);
      next.add(parentId);
      return next;
    });
  }, []);
  useLayoutEffect(() => {
    const id = revealedRow.current;
    if (!id) return;
    revealedRow.current = null;
    const content = contentRef.current;
    const row = content ? findHistoryRow(content, id) : null;
    if (row) refocusHistoryRow(row);
  }, [expandedParents, visibleAcpCount]);

  // A person's own rename, once the live list has caught up with it: the chat is at the top, so
  // bring it into view and give back the focus the move took (V1-R6-1, ruling 16). The entry
  // leaves `ownMoves` here, which ends its lift in any hold taken from now on, because the live
  // order already holds the move. A chat the list does not hold has nothing to show.
  useLayoutEffect(() => {
    if (ownMoves.current.size === 0) return;
    let reflected: string | null = null;
    for (const [id, move] of ownMoves.current) {
      const row = sessions.find((candidate) => candidate.id === id);
      if (!row) {
        ownMoves.current.delete(id);
      } else if (Date.parse(row.updated_at) >= Date.parse(move.activityAt)) {
        ownMoves.current.delete(id);
        reflected = id;
      }
    }
    const content = contentRef.current;
    const row = reflected && content ? findHistoryRow(content, reflected) : null;
    if (!row) return;
    refocusHistoryRow(row);
    const viewport = scrollAreaRef.current?.viewportRef.current;
    if (viewport) scrollHistoryRowIntoView(viewport, row);
  }, [sessions, dateGroups]);

  // The newest `loadSessions` call. Only its answer is applied: see the check after the read.
  const latestLoad = useRef(0);
  const loadSessions = useCallback(async () => {
    const load = ++latestLoad.current;
    const includeSubagents = showSubagents;
    const hasCachedSessions = getCachedSessionList() !== null;
    if (!hasCachedSessions) {
      setIsLoading(true);
      setShowSkeleton(true);
      setShowContent(false);
      setError(null);
    }
    try {
      // `partial`: the cache was cold, so this is only the newest page and the full
      // read that fills the cache is on its way; `subscribeSessionList` below
      // swaps the rest in when it lands, under the same hold as any live change.
      const head = await refreshSessionListHead(includeSubagents);
      // A later call owns the list now (the toggle pressed again, a delete, an
      // import). The cache hands a superseded read its own answer back, and reads
      // land in any order: the "off" read of an on-off-on burst, landing last,
      // put the list without runs under a toggle that was on, until the next
      // emit. The cache already publishes only the latest read's answer.
      if (load !== latestLoad.current) return;
      // The fresh rows and the end of loading commit TOGETHER: an urgent
      // `setIsLoading(false)` beside a transition would reveal the stale rows
      // for the frames before the transition lands. `rowsReadWithSubagents`
      // with them, so a hold is taken again in the render that brings the rows.
      startTransition(() => {
        setSessions(head.sessions);
        setAcpTotal(head.acpTotal);
        setRowsReadWithSubagents(includeSubagents);
        setError(null);
        setIsLoading(false);
      });
    } catch (err) {
      if (load !== latestLoad.current) return;
      console.error('Failed to load sessions:', err);
      // As on success, reveal only once the rows commit. The cache may
      // have been cleared or filled while the request was in flight.
      const cached = getCachedSessionList();
      startTransition(() => {
        setSessions(cached ?? []);
        setAcpTotal(undefined);
        setError(cached === null ? HISTORY_LOAD_ERROR : null);
        setIsLoading(false);
      });
    }
  }, [showSubagents]);

  useEffect(() => {
    loadSessions();
  }, [loadSessions]);

  // Stay live while open. The shared cache is mutated (and emits here) by a
  // rename on the name channel and by any create / diverge / delete on the
  // list channel, in this window or a sibling, so the list reflects a branch
  // or a rename without a remount.
  useEffect(() => {
    return subscribeSessionList(() => {
      const cached = getCachedSessionList();
      if (cached) {
        startTransition(() => {
          setSessions(cached);
          setAcpTotal(undefined);
        });
      }
    });
  }, []);

  // The skeleton-to-content reveal on a cold load. `showContent`, not
  // `showSkeleton`, is the "already revealed" guard, and that is load-bearing:
  // this effect WRITES `showSkeleton`, so keeping it in the deps would re-run
  // the effect on the next render and the cleanup would cancel the reveal it
  // had just armed.
  useEffect(() => {
    if (isLoading || showContent) return undefined;
    setShowSkeleton(false);
    const revealTimer = setTimeout(() => setShowContent(true), 10);
    // Unmounting inside that 10ms window must disarm it, or the callback
    // setStates an unmounted tree (on CI it fired after jsdom was gone).
    return () => clearTimeout(revealTimer);
  }, [isLoading, showContent]);

  // A warm open whose fresh page is slow shows the skeleton after the delay.
  useEffect(() => {
    if (!isLoading || showSkeleton || showContent) return undefined;
    const skeletonTimer = setTimeout(() => setShowSkeleton(true), HISTORY_SKELETON_DELAY_MS);
    return () => clearTimeout(skeletonTimer);
  }, [isLoading, showSkeleton, showContent]);

  const handleRename = useCallback((session: Session) => setRenameTarget(session), []);
  const handleDelete = useCallback((session: Session, control: 'row' | 'more') => {
    deleteAskedFrom.current = { sessionId: session.id, control };
    setDeleteTarget(session);
  }, []);
  const handleDeclassify = useCallback((session: Session) => setDeclassifyTarget(session), []);
  const handleDiverge = useCallback((session: Session) => void diverge(session.id), [diverge]);
  // About THIS screen's row, so a refusal toast goes when the person leaves
  // the screen (`scope: 'screen'`, T3-SH-11) rather than following them into the
  // chat they open next.
  const handleExport = useCallback(
    (session: Session) => void exportConversation(session.id, session.name, { scope: 'screen' }),
    []
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!deleteTarget) return;
    const target = deleteTarget;
    // The row is on its way out: nothing to give focus back to.
    deleteAskedFrom.current = null;
    setDeleteTarget(null);

    try {
      await deleteConversation(target.id);
      setSessions((current) => current.filter((session) => session.id !== target.id));
      toastSuccess({ title: CHAT_DELETED });
    } catch (err) {
      console.error('Error deleting session:', err);
      toastError({
        title: chatRowCopy.deleteDialog.failed,
        msg: err instanceof Error ? err.message : String(err),
      });
    }
    await loadSessions();
  }, [deleteTarget, loadSessions]);

  const handleImportSession = useCallback(
    async (json: string) => {
      await importSession({ body: { json }, throwOnError: true });
      toastSuccess({ title: CHAT_IMPORTED });
      // ⚠ Announce BEFORE the local reload, not instead of it and not after. An
      // import is a membership change, and the sidebar, Home and any History
      // pane in ANOTHER window learn of it here, over the list channel. First
      // also means `loadSessions` dedupes onto the request this starts.
      //
      // An imported chat carries its transcript, so unlike a freshly created
      // one it is listable the moment it lands (`GET /sessions` INNER JOINs
      // `messages`).
      notifySessionListChanged();
      await loadSessions();
    },
    [loadSessions]
  );

  // The row is stale the moment the daemon answers: its glyph and its menu key
  // on `privacy_tier`. Patch the shared cache as well as this pane's list, so
  // the sidebar and any second History pane stop marking it too.
  const handleDeclassified = useCallback((sessionId: string) => {
    const markPublic = (currentSessions: Session[]) =>
      currentSessions.map((session) =>
        session.id === sessionId
          ? {
              ...session,
              privacy_tier: 'public' as const,
              privacy_reason: 'declassified_by_user',
            }
          : session
      );
    updateCachedSessionList(markPublic);
    setSessions(markPublic);
    setDeclassifyTarget(null);
  }, []);

  const renderRow = (session: Session, nested = false) => (
    <HistoryRow
      key={session.id}
      nested={nested}
      session={session}
      onSelectSession={onSelectSession}
      sessionNameById={sessionNameById}
      onRename={handleRename}
      onDelete={handleDelete}
      onExport={handleExport}
      onDiverge={handleDiverge}
      onDeclassify={handleDeclassify}
    />
  );

  /**
   * A parent's runs: the newest few, then "Show N more runs" for the rest, which unfolds them in
   * place. A filter shows every matching run at once, as it does every matching chat.
   */
  const renderRuns = (parent: Session, runs: Session[], focusedRunId: string | null) => {
    // The run holding focus stays drawn when the live order pushes it past the newest few.
    const { shown, hidden } = splitNestedRuns(runs, {
      expanded: Boolean(debouncedFilter) || expandedParents.has(parent.id),
      keep: (run) => run.id === focusedRunId,
    });
    const firstHidden = hidden > 0 ? runs.find((run) => !shown.includes(run)) : undefined;
    return (
      <div
        className="br-history-children br-fill-surface"
        role="group"
        aria-label={runsFromLabel(historyRowTitle(parent))}
        data-parent-session-id={parent.id}
      >
        {shown.map((run) => renderRow(run, true))}
        {hidden > 0 && (
          <button
            type="button"
            className="br-history-more"
            onClick={() => expandRuns(parent.id, firstHidden?.id)}
          >
            <ChevronDown className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span className="truncate">{showMoreRuns(hidden)}</span>
          </button>
        )}
      </div>
    );
  };

  const renderActualContent = () => {
    if (error) {
      return (
        <EmptyState
          icon={AlertCircle}
          title={HISTORY_LOAD_ERROR_TITLE}
          description={error}
          actions={
            <Button onClick={loadSessions} variant="secondary">
              {TRY_AGAIN}
            </Button>
          }
        />
      );
    }

    if (sessions.length === 0) {
      return (
        <EmptyState
          icon={ENTITY_ICONS.chat}
          title={HISTORY_EMPTY_TITLE}
          description={HISTORY_EMPTY}
          actions={
            <Button variant="link" onClick={() => navigate('/pair')}>
              {START_A_CHAT}
            </Button>
          }
        />
      );
    }

    if (!dateGroups.length && !acpCount && debouncedFilter) {
      return (
        <EmptyState
          icon={ENTITY_ICONS.chat}
          title={HISTORY_NO_MATCH_TITLE}
          description={HISTORY_NO_MATCH}
          compact
        />
      );
    }

    // Read once per render: the run that holds focus, which a fold must keep drawn.
    const focusedRunId = focusedNestedRunId();
    const renderRows = (rows: Session[]) => (
      <div className="session-grid biorouter-list-shell br-rows-flat">
        {rows.map((session) => {
          const children = childrenByParentId.get(session.id);
          return (
            <React.Fragment key={session.id}>
              {renderRow(session)}
              {/* One inset block for all of a parent's children, not
                  one wrapper each: a lone row inside its own wrapper is
                  `:last-child` and would otherwise lose its separator.
                  Its tie to the parent is a 2px fill rail with an elbow
                  to each run, not a line (`history.css`), and it is a
                  filled box, so the controls in it step back a ground
                  (`.br-fill-surface`). */}
              {children && renderRuns(session, children, focusedRunId)}
            </React.Fragment>
          );
        })}
      </div>
    );
    return (
      <div className="flex flex-col">
        {acpCount > 0 && (
          <AcpDisclosure
            label={ACP_CHATS}
            count={debouncedFilter ? acpCount : (acpTotal ?? acpCount)}
            expanded={isExpanded()}
            onToggle={() => toggle()}
          >
            {isExpanded() &&
              visibleAcpGroups.map((group) => (
                <AcpDisclosure
                  key={group.key}
                  label={group.label}
                  count={group.sessions.length}
                  expanded={isExpanded(group.key)}
                  onToggle={() => toggle(group.key)}
                  nested
                >
                  {group.shown.length > 0 && renderRows(group.shown)}
                </AcpDisclosure>
              ))}
            {nextAcpId && (
              <Button
                type="button"
                variant="ghost"
                onClick={() => {
                  revealedRow.current = nextAcpId;
                  setVisibleAcpCount((count) => count + VISIBLE_SESSION_BATCH);
                }}
              >
                <ChevronDown aria-hidden="true" />
                {SHOW_MORE_ACP_CHATS}
              </Button>
            )}
          </AcpDisclosure>
        )}
        {visibleDateGroups.map((group) => (
          <section key={group.key} aria-label={group.label}>
            <h2 className="br-history-bucket text-section text-text-default">{group.label}</h2>
            {renderRows(group.sessions)}
          </section>
        ))}

        {visibleSessionCount < topLevelCount && (
          <div className="flex items-center justify-center gap-2 py-6 text-supporting text-text-muted">
            <Spinner size={16} />
            <span>{LOADING_MORE_CHATS}</span>
          </div>
        )}
      </div>
    );
  };

  return (
    <>
      <MainPanelLayout removeTopPadding>
        <div className="flex-1 flex flex-col min-h-0">
          {/* The 44px band: the title with its help in an InfoTip, then the
              filter and two icon actions. The filter's placeholder carries the
              shortcut, so no sentence under the title has to. */}
          <PageHeader
            title={HISTORY_TITLE}
            info={HISTORY_INFO}
            actions={
              <>
                <FilterInput
                  ref={filterInputRef}
                  value={filter}
                  onValueChange={setFilter}
                  label={uiCopy.searchHistory}
                  placeholder={historySearchPlaceholder(uiCopy.findShortcut())}
                  className="br-history-filter"
                />
                {/* A view filter, not an action: a toggle that says whether it
                    is on (`aria-pressed`). Named by what it does, whatever its
                    state. */}
                <PageHeaderAction
                  icon={ENTITY_ICONS.agent}
                  label={SHOW_SUBAGENT_RUNS}
                  aria-pressed={showSubagents}
                  className="br-history-toggle"
                  onClick={() => setShowSubagents((value) => !value)}
                />
                <PageHeaderAction
                  icon={Upload}
                  label={IMPORT_CHAT}
                  onClick={() => setShowImportModal(true)}
                />
              </>
            }
          />

          {/* Chat history reads the CHAT measure, like Settings (operator
              decision, 2026-09-07): a row is a title on the left and stats on
              the right, so a wider column only puts air between them, and a
              row opens the live chat, which sits on this measure too.
              `measures.test.ts` asserts no `<ReadableContent` here is left on the
              default size. The scroll area is the pane's, so its bar sits at
              the window edge rather than at the column's. */}
          <ScrollArea ref={scrollAreaRef} handleScroll={handleScroll} className="flex-1 min-h-0">
            <ReadableContent size="chat" className="relative px-6 pt-2 pb-6">
              {/* Loading layer, shaped like the rows that replace it. */}
              <div
                data-history-layer="loading"
                className={`br-history-layer absolute inset-x-6 top-2 ${showSkeleton ? 'opacity-100 z-10' : 'opacity-0 z-0 pointer-events-none'}`}
              >
                {showSkeleton && <HistoryLoading />}
              </div>

              {/* Content layer: always rendered, revealed once. The pointer's
                  presence holds the order (principle 9, `historyHold.ts`); a
                  menu or tooltip portalled out of a row still counts as inside,
                  because React's enter and leave follow the component tree.
                  While hidden it takes no pointer: the rows under it are the
                  cached ones, so a click must not open a chat nobody can see,
                  and a hold must not capture an order nobody saw. */}
              <div
                ref={contentRef}
                data-history-layer="content"
                className={`br-history-layer relative ${showContent ? 'opacity-100 z-10' : 'opacity-0 z-0 pointer-events-none'}`}
                onPointerEnter={() => {
                  captureHold();
                  setPointerInside(true);
                }}
                onPointerLeave={() => {
                  setPointerInside(false);
                  setHeld(null);
                }}
              >
                {renderActualContent()}
              </div>
            </ReadableContent>
          </ScrollArea>
        </div>
      </MainPanelLayout>

      {/* Keyed by chat, so the field starts from that chat's name every time. */}
      {renameTarget && (
        <RenameChatDialog
          key={renameTarget.id}
          session={renameTarget}
          onClose={() => setRenameTarget(null)}
        />
      )}

      <ImportSessionModal
        isOpen={showImportModal}
        onClose={() => setShowImportModal(false)}
        onImport={handleImportSession}
      />

      <ConfirmationModal
        isOpen={deleteTarget !== null}
        title={chatRowCopy.deleteDialog.title}
        // The name the row showed (`historyRowTitle`), so the sentence names what the person
        // clicked and not the stored `Scheduled job: <id>` or `app:<id>` behind it.
        message={chatRowCopy.deleteDialog.message(
          deleteTarget ? historyRowTitle(deleteTarget) : ''
        )}
        confirmLabel={chatRowCopy.deleteDialog.confirm}
        cancelLabel={chatRowCopy.deleteDialog.cancel}
        confirmVariant="destructive"
        onConfirm={handleConfirmDelete}
        onCancel={() => setDeleteTarget(null)}
        onCloseAutoFocus={(event: Event) => {
          const asked = deleteAskedFrom.current;
          deleteAskedFrom.current = null;
          if (!asked) return;
          const row = contentRef.current?.querySelector<HTMLElement>(
            `[data-session-id="${CSS.escape(asked.sessionId)}"]`
          );
          const control =
            asked.control === 'more'
              ? row?.querySelector<HTMLElement>('[data-slot="row-actions"] [aria-haspopup="menu"]')
              : row?.querySelector<HTMLElement>('.br-history-row-open');
          returnFocusAfterKeyClose(event, control ?? null);
        }}
      />

      {/* Mounted only while a row is targeted, so a closed dialog holds no
          session and cannot arrive pre-satisfied by a previous row's phrase. */}
      {declassifyTarget && (
        <DeclassifySessionDialog
          session={declassifyTarget}
          onClose={() => setDeclassifyTarget(null)}
          onDeclassified={handleDeclassified}
        />
      )}
    </>
  );
});

SessionListView.displayName = 'SessionListView';

export default SessionListView;
