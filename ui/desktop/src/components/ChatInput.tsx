import { AnswerChips, type AnswerChipsHandle } from '../a2ui/ask/AnswerChips';
import type { AskPane } from '../a2ui/askPane';
import { swapParagraph, type AnswerEditor } from '../a2ui/composerDraft';
import { apiKeyShapeIn, KEY_PASTE_COPY } from '../utils/apiKeyShape';
import { onQuotedText, quoteReference } from '../utils/quotedText';
import React, {
  useRef,
  useState,
  useEffect,
  useLayoutEffect,
  useMemo,
  useCallback,
  useSyncExternalStore,
} from 'react';
import { annotationContextText, onArtifactAnnotation } from '../utils/annotationChannel';
import { ArrowUp, EyeOff } from './icons/app-icons';
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/Tooltip';
import { Button } from './ui/button';
import type { View, ViewOptions } from '../utils/navigationUtils';
import Stop from './ui/Stop';
import { ChatState } from '../types/chatState';
import { LocalMessageStorage } from '../utils/localMessageStorage';
import { useSessionWorkingDir } from './bottom_menu/useSessionWorkingDir';
import { ModelEffortChip } from './bottom_menu/ModelEffortChip';
import { FigureChips } from './artifacts/ArtifactActions';
import { ComposerFooter } from './bottom_menu/ComposerFooter';
import { useSessionUsageLimit } from './bottom_menu/useSessionUsageLimit';
import { USAGE_LIMIT_COPY } from './bottom_menu/copy';
import { modelDisplayName } from './bottom_menu/modelLabel';
import { contextWindowModelKey } from './ContextWindowIndicator';
import { draftReasoningScope, sessionReasoningScope } from '../store/reasoningEffort';
import { InfoTip } from './ui/info-tip';
import { Spinner } from './ui/spinner';
import { ComposerChips } from './composer/ComposerChips';
import { composerCardClassName } from './composer/composerCard';
import { mentionMenuAnchor } from './composer/mentionMenuPlacement';
import { ComposerPlusMenu, type ComposerTrigger } from './composer/ComposerPlusMenu';
import { QuoteFileInput } from './composer/QuoteFileInput';
import { useSkillCatalog } from './skills/useSkillCatalog';
import { useFieldGrowth } from './composer/useFieldGrowth';
import { useSendMotion } from './composer/useSendMotion';
import { useConfig } from './ConfigContext';
import { useModelAndProvider } from './ModelAndProviderContext';
import {
  NO_MODEL_COMPOSER_ACTION,
  NO_MODEL_COMPOSER_HINT,
  hasNoModelConfigured,
} from './composerNoProvider';
import MentionPopover, { DisplayItemWithMatch } from './MentionPopover';
import type { ModelCostRow } from '../hooks/useCostTracking';
import { DroppedFile, useFileDrop } from '../hooks/useFileDrop';
import { useDiverge } from '../hooks/useDiverge';
import { Workflow } from '../workflow';
import MessageQueue, { canSteerMessage } from './MessageQueue';
import { steerUnavailableReason } from './privacy/steerUnavailableCopy';
import { detectInterruption } from '../utils/interruptionDetector';
import { getSession, Message } from '../api';
import { userActionHeaders } from '../utils/userAction';
import { liveContextWindow } from '../utils/liveContextWindow';
import { isTerminalFocused } from '../utils/terminalFocus';
import type { ProviderDetails, SessionClassification } from '../api/types.gen';
import { getPredefinedModelsFromEnv } from './settings/models/predefinedModelsUtils';
import { shortcutText } from '../shortcuts/format';
import { shortcutSurface, shortcutSystem } from '../shortcuts/platform';
import { shortcut, type CommandId } from '../shortcuts/registry';
import { useStopKey } from '../shortcuts/useStopKey';
import { COMPOSER_COPY } from './composer/copy';
import { CHAT_COLUMN_CHROME } from './Layout/yieldLadder';
import {
  DictationButton,
  DictationHoldReason,
  DictationNotices,
} from './dictation/DictationButton';
import { DICTATION_ACTIONS, DICTATION_LABELS, dictationMessage } from './dictation/copy';
import { streamDecisionModels } from './dictation/dictationApi';
import {
  isDictationInserting,
  noteDictationEdit,
  type DictationTarget,
} from './dictation/dictationSession';
import { clearPrivateDraft, isPrivateDraft, markPrivateDraft } from './dictation/privateDraft';
import {
  dictationContext,
  useDictationComposer,
  type DictationNotesBinding,
} from './dictation/useDictationComposer';
import { readResolvedProviderTier } from './privacy/useBoundProviderTier';
import { ConfirmationModal } from './ui/ConfirmationModal';
import type { UserAttachment } from '../types/message';
import { useStopAcknowledgement } from '../hooks/useStopAcknowledgement';
import { isRunningState, type PinnedModelView } from '../hooks/chatStreamStore';
import { toastError, toastSuccess, toastWarning } from '../toasts';
import { useCrewComposerHold } from './crew/access/ChatCrewAccessBar';
import { cn } from '../utils';
import {
  appendComposerRef,
  joinComposerText,
  removeComposerRefAt,
  splitComposerText,
} from '../utils/composerRefs';
import {
  CHIP_COMMANDS,
  chipCommandOfInsert,
  composerTextOfSent,
  joinLeadingCommand,
  splitLeadingCommand,
} from '../utils/composerCommand';
import { findRefTags } from '../utils/resourceRefs';
import { RESTORE_CHAT_INPUT_EVENT, composerRestoreIsFor } from '../utils/composerRestore';
import {
  EMPTY_COMPOSER_DRAFT,
  beginComposerSend,
  composerDraftVersion,
  isComposerSending,
  giveBackToComposer,
  mergeComposerDraft,
  readComposerDraft,
  recordComposerDictation,
  saveComposerDraft,
  subscribeComposerGiveBack,
  type ComposerDraft,
  type DraftImage,
} from '../utils/composerDrafts';
import {
  mapComposerDictation,
  mapDictatedSpans,
  keepQueuedDictation,
  readQueuedDictation,
  postCorrectionObservations,
  type DictatedSpan,
} from '../utils/dictationLedger';
import {
  beginQueuedOffer,
  claimComposerQueue,
  composerQueueKey,
  deleteOwnedTempAttachments,
  endQueuedOffer,
  hasQueuedOfferInFlight,
  parkComposerQueue,
  returnQueuedOffer,
  subscribeQueuedOfferReturns,
  type QueuedMessage,
} from '../utils/composerQueues';
import {
  DecisionComposer,
  DECISION_CHAT_PLACEHOLDER,
  settleDecisionQuestion,
} from './decisions/DecisionComposer';
import { isDecisionProvider } from './decisions/decisionWire';
import type { DecisionSettings, PrivacyBasis } from '../utils/sessionDecisions';
import { draftDecisionModels } from './decisions/draftDecisionSettings';

/**
 * The two dictation notes the chat composer draws itself, because each carries actions of its
 * own (DD-98, "Inserting text" in `docs/dictation/surfaces.md`): MSG-INSERT-LOST, when a
 * transcript's field was gone, with **Insert here** (into this composer, at its caret) and
 * **Copy** (from this click only); and the one-time fn note (MSG-FN-CONFLICT), with **More in
 * Settings**. Each has **Dismiss**. The session decides which composer offers each one
 * (`dictationSession.ts`, `fnGestureClient.ts`), and only that one draws it.
 */
function DictationComposerNotes({
  notes,
  dictationKey,
  onOpenSpeechSettings,
}: {
  notes: DictationNotesBinding;
  dictationKey: string;
  onOpenSpeechSettings: () => void;
}) {
  const lost = React.useSyncExternalStore(notes.subscribeLost, notes.lost, notes.lost);
  const fnNote = React.useSyncExternalStore(notes.subscribeFnNote, notes.fnNote, notes.fnNote);
  const showLost = lost !== null && lost.home === dictationKey;
  const showFnNote = fnNote !== null && fnNote.key === dictationKey;
  if (!showLost && !showFnNote) return null;
  const action = 'h-auto px-0 text-supporting';
  return (
    <div className="br-dictation-notices" data-testid="dictation-composer-notes">
      {showLost && (
        // No live region here: the session announces the sentence through the notice row's own.
        <div className="br-composer-notice" data-testid="dictation-lost-notice">
          <span className="text-supporting">{dictationMessage('MSG-INSERT-LOST')}</span>
          <Button
            type="button"
            variant="link"
            size="xs"
            className={action}
            onClick={() => notes.insertLost(dictationKey)}
          >
            {DICTATION_ACTIONS.insertHere}
          </Button>
          <Button
            type="button"
            variant="link"
            size="xs"
            className={action}
            onClick={async () => {
              if (await notes.copyLost()) toastSuccess({ title: DICTATION_LABELS.copied });
              else toastError({ title: DICTATION_ACTIONS.copy, msg: DICTATION_LABELS.copyFailed });
            }}
          >
            {DICTATION_ACTIONS.copy}
          </Button>
          <Button
            type="button"
            variant="link"
            size="xs"
            className={action}
            onClick={notes.dismissLost}
          >
            {DICTATION_ACTIONS.dismiss}
          </Button>
        </div>
      )}
      {showFnNote && (
        <div className="br-composer-notice" data-testid="dictation-fn-note">
          <span className="text-supporting">{fnNote.text}</span>
          <Button
            type="button"
            variant="link"
            size="xs"
            className={action}
            onClick={() => {
              notes.dismissFnNote();
              onOpenSpeechSettings();
            }}
          >
            {DICTATION_ACTIONS.moreInSettings}
          </Button>
          <Button
            type="button"
            variant="link"
            size="xs"
            className={action}
            onClick={notes.dismissFnNote}
          >
            {DICTATION_ACTIONS.dismiss}
          </Button>
        </div>
      )}
    </div>
  );
}

const directComposerSubmits = new WeakSet<React.FormEvent>();

export function takeDirectComposerSubmit(event: React.FormEvent): boolean {
  return directComposerSubmits.delete(event);
}

/**
 * Queued messages as a draft, for a composer with no chat to keep a queue for.
 * Every image a queued message carries is a temp file the composer staged
 * (`canUploadDroppedImage` requires a staged path), so each comes back as one.
 * A chip-only `/bug` was trimmed when it was queued, and is given its space
 * back (`composerTextOfSent`) so it returns as the chip: a give-back stored
 * while no composer is mounted is adopted later without passing `takeBack`.
 */
function submitComposer(
  submit: (event: React.FormEvent) => void | Promise<boolean | void>,
  event: React.FormEvent
): void | Promise<boolean | void> {
  try {
    return submit(event);
  } catch {
    return Promise.resolve(false);
  }
}

function draftOfQueuedMessages(messages: readonly QueuedMessage[]): ComposerDraft {
  return messages.reduce<ComposerDraft>((draft, message) => {
    const text = composerTextOfSent(message.content.trim());
    return mergeComposerDraft(
      {
        text,
        images: (message.attachments ?? [])
          .filter((attachment) => attachment.kind === 'image')
          .map((attachment, index) => ({
            id: `queued-${message.id}-${index}`,
            filePath: attachment.path,
            dataUrl: '',
          })),
        files: [],
        dictation: mapDictatedSpans(readQueuedDictation(message), message.content, text),
      },
      draft
    );
  }, EMPTY_COMPOSER_DRAFT);
}

/**
 * A queued message that a composer which is gone could not send. A chat's goes
 * back to that chat's queue; a composer with no chat hands it to its own draft.
 */
function handBackQueuedMessage(
  key: string | null,
  draftKey: string | undefined,
  message: QueuedMessage
): void {
  if (key) returnQueuedOffer(key, message);
  else if (draftKey) giveBackToComposer(draftKey, draftOfQueuedMessages([message]));
}

interface PastedImage {
  id: string;
  dataUrl: string; // For immediate preview
  filePath?: string; // Path on filesystem after saving
  isLoading: boolean;
  error?: string;
}

/**
 * The staged images a message carries when it is handed back or kept: the ones
 * written to a temp file. One still being read has no file yet and nothing to
 * send; one with an error was never going to be sent.
 */
function draftImagesOf(images: readonly PastedImage[]): DraftImage[] {
  return images
    .filter((image) => image.filePath && !image.error)
    .map((image) => ({
      id: image.id,
      filePath: image.filePath as string,
      dataUrl: image.dataUrl,
    }));
}

/** Back to the composer's own shape. A preview not read yet is read on apply. */
function pastedImagesOf(images: readonly DraftImage[]): PastedImage[] {
  return images.map((image) => ({
    id: image.id,
    filePath: image.filePath,
    dataUrl: image.dataUrl,
    isLoading: !image.dataUrl,
  }));
}

/** Dropped files that have finished staging. */
function draftFilesOf(files: readonly DroppedFile[]): DroppedFile[] {
  return files.filter((file) => !file.isLoading);
}

/** A command's key as a tooltip says it, or null where it has none. */
const keyOf = (id: CommandId) => shortcutText(shortcut(id), shortcutSystem(), shortcutSurface());

// Constants for image handling
const MAX_IMAGES_PER_MESSAGE = 5;
const MAX_IMAGE_SIZE_MB = 3;

// The context window assumed until the model's own is known.
const TOKEN_LIMIT_DEFAULT = 128000; // fallback for custom models that the backend doesn't know about

/**
 * How old a cached provider catalog may be and still settle the window on a mount
 * without asking the daemon again, when it names the chat's model. Any write the
 * app's config context makes or learns of retires it sooner.
 */
const CATALOG_REUSE_MS = 30_000;

/**
 * When the cached catalog does not name the model, a new one is asked for, but
 * composers mounting together (a tab switch under StrictMode, a split) share it.
 */
const CATALOG_UNNAMED_REUSE_MS = 1_000;

/**
 * The context window a provider catalog names for `model`, or `null` when it
 * names none. One reader for the two catalogs the composer consults: the app's
 * cached copy and the fetch its own lookup starts (see `loadProviderDetails`).
 */
function catalogContextLimit(
  catalog: readonly ProviderDetails[] | undefined,
  provider: string,
  model: string
): number | null {
  const limit = catalog
    ?.find((row) => row.name === provider)
    ?.metadata?.known_models?.find((known) => known.name === model)?.context_limit;
  return typeof limit === 'number' && limit > 0 ? limit : null;
}

// Manual compact trigger message - must match backend constant
const MANUAL_COMPACT_TRIGGER = '/compact';

// Client-side slash command: branch the conversation into a new chat. Handled
// entirely in the renderer (never sent to the agent).
const DIVERGE_TRIGGER = '/diverge';

/**
 * How many times a queued message may be offered to a submit that refuses it
 * before the composer stops retrying and says so.
 *
 * A refusal on the drain is an ORDERING artefact, not a busy signal, so this is
 * a bound rather than a poll. The store holds its `submitInFlight` latch until
 * the finishing turn's promise chain unwinds, and the `isLoading` edge that
 * starts the drain is produced INSIDE that chain, so the first offer of every
 * turn can land while the latch is still set. Each remaining step of that
 * unwind is a microtask, so one macrotask hop clears it; the two extra attempts
 * are margin for a further scheduling hop (React's passive-effect flush, the
 * store's rAF/timeout notify race). Anything still refusing after three is a
 * real "cannot send right now" (no session, or another turn already started),
 * which is reported and left QUEUED for the next drain rather than spun on.
 */
const QUEUE_DRAIN_ATTEMPTS = 3;
/**
 * The composer's input type: `--text-body`, 14 on a 20px line — THE SAME ROLE
 * the transcript sets message text in.
 *
 * This was briefly a one-off `text-[16px] leading-6`, taken from the supplied
 * composer mockups and from a request that the text be plainly "visible". It is
 * back on the scale, and the reason is what the app looks like as a whole rather
 * than what the composer looks like alone: a sentence is the SAME OBJECT before
 * and after you send it, and at 16px it visibly changed size on its way into the
 * transcript. Two type sizes for one sentence is a seam the eye catches
 * immediately, and it made the composer read as a separate application docked to
 * the chat rather than as its entry point.
 *
 * So the rule is: the composer, the user's own bubble and the model's prose all
 * render at `--text-body`. If the input should get larger, `--text-body` is what
 * moves, and all three move together.
 *
 * Kept as a named constant even though it now names one role, because the pull
 * toward a bespoke input size is clearly recurring — this is the second time —
 * and a constant with this note attached is what makes the next attempt a
 * decision rather than an accident.
 */
const COMPOSER_INPUT_TYPE_CLASS = 'text-body';

function canonicalMimeType(mimeType: string): string {
  const normalized = mimeType.toLowerCase().trim();
  return normalized === 'image/jpg' ? 'image/jpeg' : normalized;
}

function mimeTypeAllowed(mimeTypes: string[] | null, mimeType: string): boolean {
  if (!mimeTypes) return true;
  const canonical = canonicalMimeType(mimeType);
  return mimeTypes.some((allowedMimeType) => canonicalMimeType(allowedMimeType) === canonical);
}

async function validateImageDataUrl(dataUrl: string): Promise<void> {
  if (
    typeof Image === 'undefined' ||
    typeof HTMLImageElement === 'undefined' ||
    typeof HTMLImageElement.prototype.decode !== 'function'
  ) {
    return;
  }

  const img = new Image();
  img.src = dataUrl;
  await img.decode();
}

interface ModelLimit {
  pattern: string;
  context_limit: number;
}

interface ChatInputProps {
  answerEditor?: React.Ref<AnswerEditor>;
  /** This pane's questions. Absent where none can be answered (Home, a read only tab). */
  askPane?: AskPane;
  /** The last answer stopped or ended with nothing: offers **Continue** (`a2ui/askPane.ts`). */
  canContinue?: boolean;
  quoteScope?: string;
  sessionIncarnation?: string;
  sessionId: string | null;
  /**
   * The chat's classification as the chat stream's cached session row holds it.
   *
   * Preferred over this component's own read (below) whenever it is present: the
   * reply stream now states the POST-ratchet classification in its own first
   * frames, so the row is current from turn START rather than from whenever the
   * probe happened to fire.
   */
  sessionRowPrivacyTier?: SessionClassification;
  /**
   * Issue #56 / F2 — what THIS chat actually runs on (`BaseChat.chatBinding`):
   * the session row's own provider and model, or the one a turn reported when
   * the privacy barrier had to repair the binding mid-turn.
   *
   * ⚠ It is the composer's model chip and context gauge that this fixes. Both
   * stated the app's GLOBAL selection, while `restore_provider_from_session`
   * binds the row's — so a private chat running on Versa showed
   * `claude-opus-5` and measured its usage against Claude's 1M window instead
   * of the 400k one really in play. Preferring this binding is a no-op whenever
   * it names what was already selected, which is the common case.
   */
  effectiveModel?: PinnedModelView;
  /**
   * Send the composed message. Resolving FALSE means the submit was REFUSED
   * silently and the composer still owns the text (see
   * `ChatStreamController.handleSubmit`); the composer must then put the text
   * back, or keep the message queued, instead of clearing it. A handler that
   * resolves `undefined` predates the contract and counts as accepted.
   */
  handleSubmit: (e: React.FormEvent) => void | Promise<boolean | void>;
  chatState: ChatState;
  setChatState?: (state: ChatState) => void;
  onStop?: (continuationPending?: boolean) => boolean | void | Promise<boolean | void>;
  onAbandonContinuation?: () => void | Promise<void>;
  /** Keep composed text editable but prevent submission until an ownership gate resolves. */
  submissionBlocked?: boolean;
  /** BR-61 soft interrupt: inject text into the turn that is already running
   * (no cancel, no lost work). Resolves false when there was nothing to steer,
   * in which case the caller must send/queue the text normally. */
  onSteer?: (text: string) => Promise<boolean>;
  commandHistory?: string[];
  initialValue?: string;
  /**
   * The owning tab's draft address: a sessionless tab key, a tab+session key
   * for an existing chat, or Home's key. The owner retains it while the tab exists.
   *
   * With a key, what the composer holds is not this instance's alone: it is
   * seeded from, and saved on every change to, the draft in
   * `utils/composerDrafts.ts`, and a message a send did not take is handed back
   * THROUGH the key — even after this instance is gone. That is what lets an
   * unsent new chat survive the rebuilds a person never sees — a failed start
   * remounting the composer, a tab switch, a split, leaving /pair — and it is
   * the composer's only addressable identity: no other composer can be reached
   * under it. See that module for the lifetime and why it is bounded.
   */
  draftKey?: string;
  /** Shared with the session creator so the first reply inherits this draft’s choice. */
  reasoningDraftKey?: string;
  droppedFiles?: DroppedFile[];
  onFilesProcessed?: () => void;
  setView: (view: View, options?: ViewOptions) => void;
  totalTokens?: number;
  accumulatedInputTokens?: number;
  accumulatedOutputTokens?: number;
  /**
   * #22 — the transcript LENGTH, not the array. The composer only ever asks
   * "is the conversation empty?", and taking the whole array as a prop made
   * this 1900-line component re-render on every streamed token (the array
   * identity changes per event, the length almost never does).
   */
  messagesLength?: number;
  /**
   * Whether the placeholder invites a follow-up ("Ask a follow-up") rather than
   * the open question ("Ask Biorouter anything…"). Presentation only: it reads
   * nothing else and is read by nothing else.
   *
   * Absent, it follows `messagesLength > 0`, which is what every caller that does
   * not track a provisional row gets. A caller that DRAWS a message before the
   * store holds it (a new chat's first send, `summary/useFirstSend.ts`) states it
   * here, so the placeholder changes once with what the person sees and not 0.7 s
   * later for no event they can see.
   *
   * ⚠ Never fold that provisional row into `messagesLength` instead: that prop
   * also arms the turn tier probe (`turnTierProbeRef`, a privacy read's timing)
   * and is `workingDirIsLocked`'s fallback, and neither may move for a row the
   * store does not hold yet.
   */
  followUp?: boolean;
  /**
   * #44 — authoritative working-dir lock, derived by the owner of the session
   * metadata (BaseChat, via `deriveWorkingDirLocked`). `messagesLength` alone
   * misleads while a resumed transcript hydrates (0 for a non-empty session)
   * and after a failed optimistic first submit (>0 for a server-empty
   * session), so when this prop is provided it wins; the `messagesLength > 0`
   * fallback keeps callers that do not track session metadata working.
   */
  workingDirLocked?: boolean;
  sessionCosts?: {
    [key: string]: {
      inputTokens: number;
      outputTokens: number;
      totalCost: number;
    };
  };
  /** Real per-model usage rows from the token ledger (Issue #1 breakdown). */
  modelCostRows?: ModelCostRow[];
  /** Reads the chat's usage ledger again: the cost card calls it each time it opens. */
  reloadCost?: () => void;
  workflow?: Workflow | null;
  workflowAccepted?: boolean;
  initialPrompt?: string;
  toolCount: number;
  append?: (message: Message) => void;
  onWorkingDirChange?: (newDir: string) => void;
  /** Optional override for vision capability. When the chat is bound to a
   * specific session whose model differs from the user's global default
   * (notably tabs and split panes), the override reflects the session's actual
   * model. Falls back to the global ModelAndProviderContext flag when
   * undefined. */
  supportsVisionOverride?: boolean;
  supportedInputMimeTypesOverride?: string[] | null;
  /**
   * Take the keyboard focus when this composer MOUNTS (default true). Read at
   * mount only; later changes do nothing.
   *
   * False for a split pane that is not the focused one. Every pane's composer
   * mounts at once when /pair is rebuilt (coming back from Settings or Home), a
   * focus inside a pane makes that pane the focused one, and the last composer
   * to mount won: measured in the dev app, after resuming the draft showing in
   * the left pane, the caret and the focused pane were the right pane's chat.
   */
  autoFocus?: boolean;
  /**
   * Open this chat's decision monitors (`MonitorsDialog`), from the `+` menu.
   * Before the chat exists (Home, a blank chat) the caller opens the dialog in
   * draft mode, and the draft starts with the chat's first message (DR-33,
   * design §4). Absent, the menu offers no row.
   */
  onOpenDecisionMonitors?: () => void;
  /**
   * Moves when a stored usage limit notice lands in the transcript (`BaseChat`, from
   * `conversation/usageLimitNotice.ts`), so the composer reads the chat's limit again at once.
   * The notice itself never pauses the composer: the daemon's answer does, because an old notice
   * stays in the transcript after the limit is raised.
   */
  usageLimitNoticeKey?: string;
  /**
   * DR-33: why this chat is public when a decision model made it so (the daemon's
   * `privacyBasis`, read by `BaseChat`), for the model chip's tip and its switch.
   */
  privacyBasis?: PrivacyBasis | null;
  /**
   * DR-33: the decision settings drafted for a chat that does not exist yet, which its
   * start will carry. A new chat's dictation names their models, so the daemon judges
   * the chat as the start will make it.
   */
  draftDecisionSettings?: DecisionSettings | null;
  /** A subagent's own chat. It starts no subagents, so its model menu has no Multiplex switch. */
  subagentChat?: boolean;
}

/** Answers need this much room beside the pane's gutters (a pane of 320px). */
const ANSWERS_MIN_WIDTH = 320 - CHAT_COLUMN_CHROME;
/** The same test as for a follow-up: a path is an answer, `/compact` is not. */
const STARTS_WITH_COMMAND = /^\/[^\s/]+(?:\s|$)/;
const noQuestions = () => () => {};
const noQuestion = () => undefined;

export default function ChatInput({
  answerEditor,
  askPane,
  canContinue,
  quoteScope: providedQuoteScope,
  sessionIncarnation,
  sessionId,
  sessionRowPrivacyTier,
  effectiveModel,
  handleSubmit,
  chatState = ChatState.Idle,
  setChatState,
  onStop,
  onAbandonContinuation,
  submissionBlocked: submissionBlockedByOwner = false,
  onSteer,
  commandHistory = [],
  initialValue = '',
  draftKey,
  reasoningDraftKey,
  droppedFiles = [],
  onFilesProcessed,
  setView,
  totalTokens,
  accumulatedInputTokens,
  accumulatedOutputTokens,
  messagesLength = 0,
  followUp,
  workingDirLocked,
  sessionCosts,
  modelCostRows,
  reloadCost,
  workflowAccepted,
  initialPrompt,
  toolCount,
  append: _append,
  onWorkingDirChange,
  supportsVisionOverride,
  supportedInputMimeTypesOverride,
  autoFocus = true,
  onOpenDecisionMonitors,
  usageLimitNoticeKey,
  privacyBasis,
  draftDecisionSettings,
  subagentChat = false,
}: ChatInputProps) {
  const [anonymousReasoningDraftKey] = useState(() => crypto.randomUUID());
  // One catalog for the `+` menu's skills and the model menu's Multiplex switch, so they agree.
  const skillCatalog = useSkillCatalog(sessionId);
  // A new chat's unsent message, as its tab last held it. Read ONCE, in the
  // first render, and used to seed state rather than applied by an effect: an
  // effect would run after a first render showing an empty box, and after the
  // `[initialValue]` effect below. The stamp read with it is how the draft
  // effects below tell whether anyone wrote under this key after this render.
  const [seed] = useState<{ draft: ComposerDraft | undefined; version: number } | undefined>(() =>
    draftKey
      ? { draft: readComposerDraft(draftKey), version: composerDraftVersion(draftKey) }
      : undefined
  );
  const seedDraft = seed?.draft;
  // The stamp of the store write this box reflects: the seed's, then each save
  // this composer makes.
  const draftVersionRef = useRef(seed?.version ?? 0);
  const [_value, setValue] = useState(seedDraft?.text ?? initialValue);
  const [displayValue, setDisplayValue] = useState(seedDraft?.text ?? initialValue); // For immediate visual feedback
  // (`isFocused` used to live here, mirroring the textarea's focus into React
  // purely so the card could paint a ring. The card now asks CSS directly with
  // `has-[textarea:focus]`, which is one source of truth instead of two and
  // cannot fall out of sync with the DOM the way a mirrored flag can.)
  const [pastedImages, setPastedImages] = useState<PastedImage[]>(() =>
    pastedImagesOf(seedDraft?.images ?? [])
  );
  const pastedImagesRef = useRef(pastedImages);
  pastedImagesRef.current = pastedImages;
  const freshPlainText = useRef<string | null>(null);
  // What the box holds, as of the last render OR the last synchronous change
  // this component made without waiting for one (a send clearing it, a give-back
  // filling it). The draft is saved from these on the way out, and an unmount
  // can land between a state update and its render — so a ref that only
  // followed renders would save the box as it was BEFORE the send cleared it.
  const displayValueRef = useRef(displayValue);
  displayValueRef.current = displayValue;
  const dictatedSpansRef = useRef<DictatedSpan[]>(seedDraft?.dictation ?? []);
  const ledgerTextRef = useRef(displayValue);
  const fieldEditRef = useRef<{ text: string; caret: number } | null>(null);
  const mapLedger = useCallback((after: string) => {
    const edit = fieldEditRef.current;
    dictatedSpansRef.current = mapComposerDictation(
      dictatedSpansRef.current,
      ledgerTextRef.current,
      after,
      edit?.text === after,
      edit?.caret
    );
    ledgerTextRef.current = after;
    fieldEditRef.current = null;
  }, []);
  // This effect precedes draft saves, including a replacement composer's seed read.
  useLayoutEffect(() => {
    if (freshPlainText.current !== displayValue) freshPlainText.current = null;
    mapLedger(displayValue);
  }, [displayValue, mapLedger]);
  const releaseComposerText = useCallback(
    (reason: 'send' | 'queue' | 'steer' | 'drop'): DictatedSpan[] => {
      mapLedger(displayValueRef.current);
      const spans = reason === 'drop' ? [] : dictatedSpansRef.current;
      dictatedSpansRef.current = [];
      ledgerTextRef.current = '';
      return spans;
    },
    [mapLedger]
  );

  // Loading gates composer operations; live work drives the visual activity
  // indicator. LoadingConversation is intentionally only in the former.
  const isLoading = chatState !== ChatState.Idle;
  const isWorking = isRunningState(chatState);
  const wasLoadingRef = useRef(isLoading);
  const isLoadingNowRef = useRef(isLoading);
  isLoadingNowRef.current = isLoading;

  // THE CHAT'S USAGE LIMIT (docs/agent-loop/usage-limits.md). Read when the chat opens, after
  // every turn and when a stored limit notice lands; the cost card in the footer shows and
  // changes it through the same controller. While the daemon says a limit holds the chat, Send
  // is off and a one-line notice says why, with the way out.
  const [turnsEnded, setTurnsEnded] = useState(0);
  const wasLoadingForLimitRef = useRef(isLoading);
  useEffect(() => {
    if (wasLoadingForLimitRef.current && !isLoading) setTurnsEnded((count) => count + 1);
    wasLoadingForLimitRef.current = isLoading;
  }, [isLoading]);
  // Read again whenever the chat's recorded usage moves, not only when a turn ends: a title's
  // side call lands after the turn (the store's post-turn naming poll carries it into the live
  // counters), and the near-limit mark must not wait for the next one.
  const usageSignature =
    (accumulatedInputTokens ?? 0) +
    (accumulatedOutputTokens ?? 0) +
    (modelCostRows ?? []).reduce((sum, row) => sum + (row.totalTokens ?? 0), 0);
  const usageLimit = useSessionUsageLimit(
    sessionId,
    `${turnsEnded}:${usageLimitNoticeKey ?? ''}:${usageSignature}`
  );
  // A chat with no id yet has no per-chat limit, but the monthly one already holds it.
  const usagePausedForMonth = !sessionId && usageLimit.month?.reached === true;
  const usagePaused = usageLimit.state?.paused === true || usagePausedForMonth;
  const usagePausedBy = usagePaused
    ? usagePausedForMonth
      ? 'month'
      : (usageLimit.state?.reason ?? 'chat')
    : null;
  const usagePausedByEstimate = usageLimit.state?.pausedByEstimate === true;
  const submissionBlocked = submissionBlockedByOwner || usagePaused;
  const openUsageSettings = () => {
    const options: ViewOptions & { section: string } = { section: 'usage' };
    setView('settings', options);
  };

  // The queue — renderer memory only, and the CHAT's rather than this
  // instance's: it is parked under the chat's key when this composer unmounts
  // and claimed by the next composer for the same chat. See
  // `utils/composerQueues.ts` for the two states a message can be in and why.
  const queueKey = composerQueueKey(sessionId);
  const queueKeyRef = useRef(queueKey);
  queueKeyRef.current = queueKey;
  const queueDraftKeyRef = useRef(draftKey);
  queueDraftKeyRef.current = draftKey;
  const [queuedMessages, setQueuedMessages] = useState<QueuedMessage[]>([]);
  const queuedMessagesRef = useRef(queuedMessages);
  queuedMessagesRef.current = queuedMessages;
  // Offers refused once and waiting for their next attempt's timer: out of the
  // queue, and not handed to any submit right now.
  const retryingQueuedOffersRef = useRef(new Map<string, QueuedMessage>());
  // Offers handed to a submit that has not answered. They belong to that submit.
  const pendingQueuedOfferIdsRef = useRef(new Set<string>());
  // A claimed queue whose turn ended while no composer was mounted: drain it at
  // the first idle render, as that turn's end would have.
  const drainWhenIdleRef = useRef(false);
  const queueDisposedRef = useRef(false);
  const queuePausedRef = useRef(false);
  // What `queuePausedRef` goes back to when a Stop & send that paused it settles.
  const pausedBeforeStopAndSendRef = useRef<boolean | null>(null);
  const editingMessageIdRef = useRef<string | null>(null);
  const continuationQueuedMessageIdRef = useRef<string | null>(null);
  const [lastInterruption, setLastInterruption] = useState<string | null>(null);
  const lastInterruptionRef = useRef(lastInterruption);
  lastInterruptionRef.current = lastInterruption;

  const { getProviders, read, providersList } = useConfig();
  // The app's one cached copy of the provider catalog, for the window lookup
  // to read at call time (see loadProviderDetails).
  const providersListRef = useRef(providersList);
  providersListRef.current = providersList;
  const {
    getCurrentModelAndProvider,
    currentModel,
    currentProvider,
    modelConfigStatus,
    currentModelSupportsVision: globalSupportsVision,
    currentModelSupportedInputMimeTypes: globalSupportedInputMimeTypes,
  } = useModelAndProvider();
  // Prefer the session-scoped flag when provided. This matters when several
  // chats are open at once (each may be bound to a different model than the
  // user's global default) and after per-session model switches.
  const currentModelSupportsVision =
    supportsVisionOverride !== undefined ? supportsVisionOverride : globalSupportsVision;
  const currentModelSupportedInputMimeTypes =
    supportedInputMimeTypesOverride !== undefined
      ? supportedInputMimeTypesOverride
      : globalSupportedInputMimeTypes;
  const [tokenLimit, setTokenLimit] = useState<number>(TOKEN_LIMIT_DEFAULT);
  const [isTokenLimitLoaded, setIsTokenLimitLoaded] = useState(false);
  // Counts window lookups so only the newest one may settle (see loadProviderDetails).
  const tokenLimitRequestRef = useRef(0);
  // While a lookup waits on its own catalog fetch: how it reads the app's cached
  // catalog when that lands or moves first (see loadProviderDetails).
  const catalogWaitRef = useRef<((catalog: readonly ProviderDetails[] | undefined) => void) | null>(
    null
  );
  // The chat's state one render ago, so the idle re-read below fires once per
  // finished turn rather than on every render.
  const previousGaugeChatStateRef = useRef(chatState);
  // The model the footer ring must measure for now: this chat's binding, else the
  // app's selection. `tokenLimitModel` is the model the window in `tokenLimit`
  // was looked up for. The ring draws a window only when the two agree, and
  // nothing while the chat loads (V2-R4-1, round 5): until the row lands there is
  // no binding, and the lookup meanwhile measures the model for new chats.
  const contextModel = contextWindowModelKey(effectiveModel, currentProvider, currentModel);
  /**
   * The chat's main model is a decision model: there is no LLM loop, each message
   * is the state the chat's question is asked of, and the reply is one decision
   * card. The question is set above the text box (`DecisionComposer`).
   */
  const decisionChat = isDecisionProvider(effectiveModel?.provider ?? currentProvider);
  const [tokenLimitModel, setTokenLimitModel] = useState<string | null>(null);
  // V2-R8-3. This composer's lasting identity: the same from an empty chat to
  // the chat its first message starts. That message REMOUNTS the composer
  // (`BaseChat` draws it centred in an empty chat and in the bar under a
  // transcript), so what the Tools chip, the model chip and the folder state is
  // handed to the new mount under this key (`composer/composerHandOff.ts`).
  // `draftKey` comes second: `BaseChat` re-keys it to the chat once one exists.
  const handOffKey = reasoningDraftKey ?? draftKey;
  // The footer's folder: this chat's own, never the app default standing in
  // for it while the row loads (V2-R7-3; see the hook).
  const { workingDir: composerWorkingDir, setWorkingDir: setComposerWorkingDir } =
    useSessionWorkingDir(sessionId, handOffKey);

  // Branch-the-conversation action shared with the message-level Diverge button.
  const { diverge } = useDiverge();

  /**
   * The chat's privacy tier, for the two composer surfaces that need it
   * (issue #56, §14.2 / §14.5): the model chip's dot and the extension
   * selector's pairing state.
   *
   * Its own effect rather than a second read inside the working-directory one
   * above, because it must re-read when a turn ENDS — the classification
   * ratchets on the provider bind, so a chat that becomes private mid-session
   * would otherwise keep showing the tier it had when the composer mounted.
   * Folding it into the working-directory fetch would also re-apply a
   * server-side `working_dir` over a change the user had just made locally.
   *
   * Left `undefined` on any failure. That is not "public": both consumers treat
   * an unresolved tier as "judge nothing", because walling a working tool on a
   * failed read is the same defect as hiding it.
   */
  const [ownPrivacyTierRead, setOwnPrivacyTierRead] = useState<SessionClassification | undefined>(
    undefined
  );

  /**
   * The chat's tier, with the STREAM's answer preferred over this component's
   * own read.
   *
   * ⚠ This is what retires the F-12 probe's premise. That probe exists because
   * "the composer cannot see the ratchet directly — no event announces it"; the
   * reply stream now does, in its first frames, so `sessionRowPrivacyTier` is
   * current from turn START while the probe cannot fire until the transcript
   * has grown. The probe is KEPT as the fallback: an observer surface, a
   * transcript view, or any caller that does not thread the row still needs an
   * answer, and its own read is the only one they have.
   *
   * Both sources are the daemon's own answer, so preferring the fresher one
   * cannot make the composer less restrictive than the truth — the property the
   * probe's ⚠ turns on.
   */
  const sessionPrivacyTier = sessionRowPrivacyTier ?? ownPrivacyTierRead;
  // Which chat `sessionPrivacyTier` is a statement about, and the ordering of the
  // reads that produced it. Refs rather than effect-locals because the reads are
  // now issued from two effects (the bind below and the turn watcher after it)
  // and both must share one generation counter — "last to land" is not "newest",
  // and a slow read from before a rebind must not answer for the chat after it.
  const tierSessionRef = useRef<string | null>(null);
  const tierGenerationRef = useRef(0);

  const readSessionPrivacyTier = useCallback(async () => {
    if (!sessionId) return;
    const issued = ++tierGenerationRef.current;
    try {
      const response = await getSession({
        path: { session_id: sessionId },
        // The row, not the transcript: `privacy_tier` is all this reads, and the
        // same query as the folder's read (`useSessionWorkingDir`), so a mount's
        // two reads share one request (`utils/sessionReadCoalescing.ts`).
        query: { metadata_only: true },
        // Issue #56 Task 58: and this read is *about* the tier, so it is
        // exactly the read the gate refuses without the header.
        headers: await userActionHeaders(),
      });
      if (issued !== tierGenerationRef.current) return;
      if (tierSessionRef.current !== sessionId) return;
      if (response.data?.privacy_tier) {
        setOwnPrivacyTierRead(response.data.privacy_tier);
      }
    } catch (error) {
      console.error('[ChatInput] Failed to read the session privacy tier:', error);
    }
  }, [sessionId]);

  useEffect(() => {
    // Clear FIRST, on every rebind and not only on the no-session case.
    // `BaseChat` is keyed by tab rather than by session, so this component
    // survives a move from one chat to another; keeping the old value until the
    // new read lands (or forever, if it throws) makes both consumers assert the
    // previous chat's tier about this one. In the private -> public direction
    // that greys out every model the new chat may legitimately run, and in the
    // reverse it paints a Private dot on a chat with no such guarantee.
    tierSessionRef.current = sessionId;
    tierGenerationRef.current += 1;
    setOwnPrivacyTierRead(undefined);

    if (!sessionId) {
      return;
    }

    void readSessionPrivacyTier();
    window.addEventListener('message-stream-finished', readSessionPrivacyTier);
    return () => {
      window.removeEventListener('message-stream-finished', readSessionPrivacyTier);
    };
  }, [sessionId, readSessionPrivacyTier]);

  /**
   * v1.89.0 F-12: re-read once the running turn has proved the daemon is past
   * the point where it RAISES the tier.
   *
   * A session is created `public` (`privacy_tier TEXT NOT NULL DEFAULT 'public'`
   * in `session_manager.rs`) and the daemon ratchets it as it starts a turn —
   * the stored `privacy_reason` reads `turn:<provider>`. The bind read above
   * fires between those two moments, and on the paths that create the chat
   * (Home's composer submitting, or a blank tab's first message, which keeps its
   * tab id and so does not remount this component) it reliably loses that race.
   * Nothing then re-read until the turn ENDED, so for the whole of a turn — 12 s
   * for a small local model, minutes for a real one — the extension menu labelled
   * every private extension "Unavailable in this chat (public model)" on a chat
   * the daemon had already classified private, and depressed its own
   * "Enable all (N)" to match. That is F-12, and a reload cleared it because a
   * reload re-reads.
   *
   * The composer cannot see the ratchet directly — no event announces it, which
   * is the same missing signal already written up as a KNOWN GAP over the tab
   * dot in `ChatGroupsShell.useSessionPrivacyTiers`. What it can see is the
   * transcript growing: the first message the daemon streams back is emitted
   * strictly after the turn started, hence strictly after the raise was written.
   * So: arm on the turn, fire the single re-read when the transcript first grows
   * under it.
   *
   * ⚠ **This only ever adopts the daemon's own answer, so it cannot make the
   * label less restrictive than the daemon is.** It closes the window in which
   * the composer was MORE restrictive than the truth; `extensionPairingRefused`
   * still treats an unresolved tier as "judge nothing", and enforcement was never
   * here at all (Gates C/E/F, `crates/biorouter/src/privacy/`).
   *
   * ⚠ **Once per turn, and never once the answer is `private`.** Within a chat
   * the ratchet only ever raises — so a second read during the same turn cannot
   * change the answer and would only ask the daemon again. (The read is
   * `metadata_only` now; it used to re-fetch the whole conversation too.)
   * A declassification lowers the tier by explicit user action and is still
   * picked up by the turn-end refresh and the next bind, exactly as before;
   * "still says private" is the safe direction to be wrong in meanwhile.
   */
  const turnTierProbeRef = useRef<{ armed: boolean; fired: boolean; messages: number }>({
    armed: false,
    fired: false,
    messages: 0,
  });
  useEffect(() => {
    const probe = turnTierProbeRef.current;
    if (chatState === ChatState.Idle) {
      probe.armed = false;
      probe.fired = false;
      return;
    }
    if (!probe.armed) {
      probe.armed = true;
      probe.messages = messagesLength;
      return;
    }
    if (probe.fired || messagesLength === probe.messages) return;
    probe.fired = true;
    if (!sessionId || sessionPrivacyTier === 'private') return;
    void readSessionPrivacyTier();
  }, [chatState, messagesLength, sessionId, sessionPrivacyTier, readSessionPrivacyTier]);

  // Save queue state (paused/interrupted) to storage
  useEffect(() => {
    try {
      window.sessionStorage.setItem(
        'biorouter-queue-paused',
        JSON.stringify(queuePausedRef.current)
      );
    } catch (error) {
      console.error('Error saving queue pause state:', error);
    }
  }, [queuedMessages]); // Save when queue changes

  useEffect(() => {
    try {
      window.sessionStorage.setItem(
        'biorouter-queue-interruption',
        JSON.stringify(lastInterruption)
      );
    } catch (error) {
      console.error('Error saving queue interruption state:', error);
    }
  }, [lastInterruption]);

  // Cleanup effect - save final state on component unmount
  useEffect(() => {
    return () => {
      // Save final queue state when component unmounts
      try {
        window.sessionStorage.setItem(
          'biorouter-queue-paused',
          JSON.stringify(queuePausedRef.current)
        );
        window.sessionStorage.setItem(
          'biorouter-queue-interruption',
          JSON.stringify(lastInterruption)
        );
      } catch (error) {
        console.error('Error saving queue state on unmount:', error);
      }
    };
  }, [lastInterruption]); // Include lastInterruption in dependency array

  // Timers for the bounded re-offer below. Tracked so unmounting cannot leave a
  // submit firing out of a composer that is gone.
  const queueRetryTimersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());

  // The queue's lifetime across composers: claim the chat's parked queue on
  // mount, park it on unmount. LAYOUT effects, and on mount/unmount only (the
  // key is read from its ref, so a new chat's first message binding a session
  // is not mistaken for an unmount): a pane rebuild renders the replacement
  // BEFORE this instance unmounts, so a claim made while rendering would read
  // the store one park too early. React runs every unmount's layout cleanup
  // before any mount's layout effect in the same commit, so the claim below
  // sees what the composer it replaces parked, and before anything is painted.
  useLayoutEffect(() => {
    queueDisposedRef.current = false;
    const key = queueKeyRef.current;
    const claimed = key ? claimComposerQueue(key) : undefined;
    if (key && claimed) {
      const current = queuedMessagesRef.current;
      const adopted = [
        ...claimed.messages.filter((message) => !current.some((held) => held.id === message.id)),
        ...current,
      ];
      queuedMessagesRef.current = adopted;
      setQueuedMessages(adopted);
      queuePausedRef.current = claimed.paused;
      if (claimed.interruption) setLastInterruption(claimed.interruption);
      // Not while a message of this chat is still with a submit: it answers into
      // a turn this composer will see end, and draining now would only race it.
      if (claimed.sendWhenIdle && !hasQueuedOfferInFlight(key)) drainWhenIdleRef.current = true;
    }
    const timers = queueRetryTimersRef.current;
    const retrying = retryingQueuedOffersRef.current;
    const pending = pendingQueuedOfferIdsRef.current;
    return () => {
      queueDisposedRef.current = true;
      timers.forEach((timer) => clearTimeout(timer));
      timers.clear();

      // Everything this composer holds that no submit has: offers between
      // attempts (they were being sent, so they go first), then the queue. An
      // offer a submit still has is left to that submit's answer.
      const waiting = [...retrying.values()];
      retrying.clear();
      const keep = [
        ...waiting,
        ...queuedMessagesRef.current.filter(
          (message) => !pending.has(message.id) && !waiting.some((w) => w.id === message.id)
        ),
      ];
      if (keep.length === 0) return;
      const keyNow = queueKeyRef.current;
      if (keyNow) {
        parkComposerQueue(keyNow, {
          messages: keep,
          paused: pausedBeforeStopAndSendRef.current ?? queuePausedRef.current,
          interruption: lastInterruptionRef.current,
          sendWhenIdle: waiting.length > 0 || isLoadingNowRef.current,
        });
      } else if (queueDraftKeyRef.current) {
        // No chat to send it to later: back to the draft it was typed under.
        giveBackToComposer(queueDraftKeyRef.current, draftOfQueuedMessages(keep));
      }
    };
  }, []);

  // A message of this chat that a gone composer's submit did not take.
  useLayoutEffect(() => {
    if (!queueKey) return;
    return subscribeQueuedOfferReturns(queueKey, (message) => {
      queuedMessagesRef.current = [
        message,
        ...queuedMessagesRef.current.filter((queued) => queued.id !== message.id),
      ];
      setQueuedMessages((prev) =>
        prev.some((queued) => queued.id === message.id) ? prev : [message, ...prev]
      );
      drainWhenIdleRef.current = true;
    });
  }, [queueKey]);

  useEffect(
    () => () => {
      if (continuationQueuedMessageIdRef.current) {
        continuationQueuedMessageIdRef.current = null;
        void onAbandonContinuation?.();
      }
    },
    [onAbandonContinuation]
  );

  /**
   * Send a message that came out of the queue, and KEEP IT if the submit
   * refuses it.
   *
   * Callers take the message out of the queue BEFORE calling: the accepted
   * path's promise does not resolve until the whole turn is over, so holding
   * the message until then would leave the "Next:" chip up for the length of
   * the turn and hand the next drain edge the same message to send again.
   * Refusal is therefore what this reacts to. It re-offers the message up to
   * `QUEUE_DRAIN_ATTEMPTS` times, and the message stays OUT of the queue while
   * it does, so no other control (Stop and send, steer, a second drain edge)
   * can pick up the same message and send it twice. Only a message that is
   * still refused at the bound goes back into the queue, at the head, with a
   * toast: visible and re-sendable, never silently dropped.
   *
   * The composer can unmount while an offer is out. Between attempts, the
   * unmount parks the message for the chat (the timer is cancelled with it). With
   * a submit, it stays that submit's: taken, it is done; not taken, it goes back
   * to the chat's queue through `utils/composerQueues.ts` — never both, which is
   * what used to show a running message as "Next" and send it again.
   */
  const offerQueuedMessage = useCallback(
    (message: QueuedMessage) => {
      // Captured at the offer: an answer arriving after this composer is gone
      // still belongs to the chat (or draft) the message was queued in.
      const key = queueKeyRef.current;
      const draftKeyAtOffer = queueDraftKeyRef.current;
      if (queueDisposedRef.current) {
        // A late caller on a composer that is gone (a refused steer, a resume
        // timer). The message is not in any queue any more, so hand it on.
        handBackQueuedMessage(key, draftKeyAtOffer, message);
        return;
      }
      LocalMessageStorage.addMessage(message.content);
      const offer = (attempt: number) => {
        if (queueDisposedRef.current) return;
        retryingQueuedOffersRef.current.delete(message.id);
        pendingQueuedOfferIdsRef.current.add(message.id);
        if (key) beginQueuedOffer(key, message.id);
        let acceptedSessionId = sessionId;
        const submitted = submitComposer(
          handleSubmit,
          new CustomEvent('submit', {
            detail: {
              value: message.content,
              attachments: message.attachments ?? [],
              onAcceptedSession: (id: string) => {
                acceptedSessionId = id;
              },
            },
          }) as unknown as React.FormEvent
        );
        void Promise.resolve(submitted)
          .catch(() => false)
          .then((accepted) => {
            pendingQueuedOfferIdsRef.current.delete(message.id);
            if (key) endQueuedOffer(key, message.id);
            // Only an explicit `false` is a refusal: a handler predating the
            // contract resolves `undefined` and must not be read as one.
            if (accepted !== false) {
              postCorrectionObservations(
                readQueuedDictation(message),
                acceptedSessionId ?? undefined
              );
              if (continuationQueuedMessageIdRef.current === message.id) {
                continuationQueuedMessageIdRef.current = null;
              }
              return;
            }
            // Not taken, and the composer that offered it is gone: no timer, no
            // state on a component that no longer exists. The message goes back
            // to whatever holds this chat's queue now.
            if (queueDisposedRef.current) {
              handBackQueuedMessage(key, draftKeyAtOffer, message);
              return;
            }
            if (attempt < QUEUE_DRAIN_ATTEMPTS) {
              // Next macrotask, which is all the in-flight submit's promise chain
              // needs to unwind and release its latch. Deliberately not a poll:
              // the attempt count is the whole retry budget.
              retryingQueuedOffersRef.current.set(message.id, message);
              const timer = setTimeout(() => {
                queueRetryTimersRef.current.delete(timer);
                offer(attempt + 1);
              }, 0);
              queueRetryTimersRef.current.add(timer);
              return;
            }
            setQueuedMessages((prev) =>
              prev.some((queued) => queued.id === message.id) ? prev : [message, ...prev]
            );
            toastWarning({
              title: COMPOSER_COPY.toasts.queued.title,
              msg: COMPOSER_COPY.toasts.queued.busy,
            });
          });
      };
      offer(1);
    },
    [handleSubmit, sessionId]
  );

  // Queue processing
  useEffect(() => {
    // A turn running now ends with its own edge, so a claimed queue's pending
    // drain is that edge's.
    if (isLoading) drainWhenIdleRef.current = false;
    const turnEnded = wasLoadingRef.current && !isLoading;
    const missedTurnEnd = drainWhenIdleRef.current && !isLoading;
    if ((turnEnded || missedTurnEnd) && queuedMessages.length > 0) {
      drainWhenIdleRef.current = false;
      // After an interruption, we should process the interruption message immediately
      // The queue is only truly paused if there was an interruption AND we want to keep it paused
      const shouldProcessQueue = !queuePausedRef.current || lastInterruption;

      if (shouldProcessQueue) {
        const nextMessage = queuedMessages[0];
        setQueuedMessages((prev) => {
          const newQueue = prev.filter((queued) => queued.id !== nextMessage.id);
          // If queue becomes empty after processing, clear the paused state
          if (newQueue.length === 0) {
            queuePausedRef.current = false;
            setLastInterruption(null);
          }
          return newQueue;
        });
        offerQueuedMessage(nextMessage);

        // Clear the interruption flag after processing the interruption message
        if (lastInterruption) {
          setLastInterruption(null);
          // Keep the queue paused after sending the interruption message
          // User can manually resume if they want to continue with queued messages
          queuePausedRef.current = true;
        }
      }
    }
    wasLoadingRef.current = isLoading;
  }, [isLoading, queuedMessages, offerQueuedMessage, lastInterruption]);
  const [mentionPopover, setMentionPopover] = useState<{
    isOpen: boolean;
    position: { x: number; y: number };
    query: string;
    mentionStart: number;
    selectedIndex: number;
    isSlashCommand: boolean;
  }>({
    isOpen: false,
    position: { x: 0, y: 0 },
    query: '',
    mentionStart: -1,
    selectedIndex: 0,
    isSlashCommand: false,
  });
  const mentionPopoverRef = useRef<{
    getDisplayFiles: () => DisplayItemWithMatch[];
    selectFile: (index: number) => void;
  }>(null);

  // Update internal value when initialValue changes.
  //
  // CHANGES only, not the mount. On mount the state was just initialised, so
  // this was a no-op there — except for a composer seeded with a new chat's
  // unsent message, which it would blank, deleting that message's staged
  // images from disk on the way. StrictMode runs it twice on mount; both runs
  // see an unchanged value.
  const appliedInitialValueRef = useRef(initialValue);
  useEffect(() => {
    if (appliedInitialValueRef.current === initialValue) return;
    appliedInitialValueRef.current = initialValue;
    freshPlainText.current = null;
    setValue(initialValue);
    setDisplayValue(initialValue);

    // Use a functional update to get the current pastedImages
    // and perform cleanup. This avoids needing pastedImages in the deps.
    setPastedImages((currentPastedImages) => {
      currentPastedImages.forEach((img) => {
        if (img.filePath) {
          window.electron.deleteTempFile(img.filePath);
        }
      });
      return []; // Return a new empty array
    });

    // Reset history index when input is cleared
    setHistoryIndex(-1);
    setIsInGlobalHistory(false);
    setHasUserTyped(false);
  }, [initialValue]); // Keep only initialValue as a dependency

  // Handle workflow prompt updates
  useEffect(() => {
    // If workflow is accepted and we have an initial prompt, and no messages yet, and we haven't set it before
    if (workflowAccepted && initialPrompt && messagesLength === 0) {
      freshPlainText.current = null;
      setDisplayValue(initialPrompt);
      setValue(initialPrompt);
      setTimeout(() => {
        textAreaRef.current?.focus();
      }, 0);
    }
  }, [workflowAccepted, initialPrompt, messagesLength]);

  // State to track if the IME is composing (i.e., in the middle of Japanese IME input)
  const [isComposing, setIsComposing] = useState(false);
  const [historyIndex, setHistoryIndex] = useState(-1);
  const [savedInput, setSavedInput] = useState('');
  const [isInGlobalHistory, setIsInGlobalHistory] = useState(false);
  const [hasUserTyped, setHasUserTyped] = useState(() => Boolean(seedDraft?.text));
  const textAreaRef = useRef<HTMLTextAreaElement>(null);
  const quoteFileInput = useRef<HTMLInputElement>(null);
  const plusButton = useRef<HTMLButtonElement>(null);
  // Home has no tab or session yet. Keep this route private to its mounted composer.
  const homeQuoteScope = React.useId();
  const quoteScope = providedQuoteScope ?? (sessionId ? undefined : 'home:' + homeQuoteScope);
  // The send motion: the sent text lifts from the field and Send's arrow answers
  // the press (`composer/useSendMotion.ts`).
  const sendMotion = useSendMotion();
  const playSendMotion = sendMotion.play;
  // Lines come and go smoothly as the draft grows and shrinks.
  useFieldGrowth(textAreaRef);
  const timeoutRefsRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());

  // A region the user selected in the preview panel arrives here as an already
  // written PNG. It joins `pastedImages` rather than getting a channel of its
  // own, so it inherits the whole staged-attachment contract for free — the
  // thumbnail strip, the hover-remove, the per-message cap, the vision-model
  // gate, and the path→base64 conversion at submit. A parallel mechanism would
  // have had to re-earn every one of those.
  useEffect(() => {
    return onArtifactAnnotation(sessionId, (annotation) => {
      // Deliberately NOT gated on vision support the way `handlePaste` is.
      // A paste can be incidental; dragging a rectangle cannot, and silently
      // dropping it would look like a broken feature. Staging it instead makes
      // the existing `visionMismatch` bar appear, which says the model cannot
      // read images and lets the user remove the chip or switch models.
      const id = `annotation-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      if (pastedImagesRef.current.length >= MAX_IMAGES_PER_MESSAGE) {
        window.electron.deleteTempFile(annotation.imagePath);
        toastWarning({
          title: COMPOSER_COPY.toasts.region.title,
          msg: COMPOSER_COPY.toasts.region.tooMany(MAX_IMAGES_PER_MESSAGE),
        });
        return;
      }
      const staged = {
        id,
        dataUrl: '',
        filePath: annotation.imagePath,
        isLoading: true,
      };
      pastedImagesRef.current = [...pastedImagesRef.current, staged];
      setPastedImages(pastedImagesRef.current);
      // The thumbnail is read back from the file the main process wrote; the
      // panel never had the bytes in the first place.
      void window.electron
        ?.readTempImageAsBase64(annotation.imagePath)
        .then(({ data, mimeType }) => {
          setPastedImages((current) =>
            current.map((image) =>
              image.id === id
                ? { ...image, dataUrl: `data:${mimeType};base64,${data}`, isLoading: false }
                : image
            )
          );
          setDisplayValue((current) => {
            const context = annotationContextText(annotation);
            // After the prose, not over a `/bug ` chip: trimming the whole text
            // would eat the space that makes the command a chip.
            const { command, prose } = splitLeadingCommand(current);
            return joinLeadingCommand(
              command,
              prose.trim() ? `${prose.trimEnd()}\n\n${context}\n` : `${context}\n`
            );
          });
        })
        .catch(() => {
          window.electron.deleteTempFile(annotation.imagePath);
          setPastedImages((current) => current.filter((image) => image.id !== id));
          toastWarning({
            title: COMPOSER_COPY.toasts.region.title,
            msg: COMPOSER_COPY.toasts.region.unreadable,
          });
        });
      textAreaRef.current?.focus();
    });
  }, [sessionId]);

  // (The `insert-chat-input` channel used to live here. Its only dispatcher was
  // the landing state's suggestion chips, which are gone, so the listener went
  // with them rather than being left as a receiver nobody calls. The `restore-`
  // channel above is a different mechanism and is still live.)

  // Use shared file drop hook for ChatInput
  const {
    droppedFiles: localDroppedFiles,
    setDroppedFiles: setLocalDroppedFiles,
    isDraggingOver,
    handleDrop: handleLocalDrop,
    handleDragEnter: handleLocalDragEnter,
    handleDragOver: handleLocalDragOver,
    handleDragLeave: handleLocalDragLeave,
  } = useFileDrop(() =>
    // Files the parent still holds are shown from there, not twice.
    (seedDraft?.files ?? []).filter((file) => !droppedFiles.some((held) => held.id === file.id))
  );

  // Merge local dropped files with parent dropped files. Keep every dropped
  // item visible: model capability determines whether an image is uploaded as
  // content or sent as a filesystem path, never whether the drop disappears.
  const allDroppedFiles = useMemo(() => {
    return [...droppedFiles, ...localDroppedFiles];
  }, [droppedFiles, localDroppedFiles]);

  // ---- What the box holds, and handing a message back to it -----------------
  //
  // "Your message was kept" promises the MESSAGE: its text, its staged images
  // and its dropped files. It used to keep the text alone — the image was gone
  // from a failed start while the toast said otherwise, measured on 1.90.4.
  const localDroppedFilesRef = useRef(localDroppedFiles);
  localDroppedFilesRef.current = localDroppedFiles;
  const parentDroppedFilesRef = useRef(droppedFiles);
  parentDroppedFilesRef.current = droppedFiles;
  const draftKeyRef = useRef(draftKey);
  draftKeyRef.current = draftKey;

  /** Everything the person would lose if this composer vanished right now. */
  const heldDraft = useCallback(
    (): ComposerDraft => ({
      text: displayValueRef.current,
      ...(dictatedSpansRef.current.length ? { dictation: dictatedSpansRef.current } : {}),
      images: draftImagesOf(pastedImagesRef.current),
      files: draftFilesOf([...parentDroppedFilesRef.current, ...localDroppedFilesRef.current]),
    }),
    []
  );

  /**
   * Show `next`, replacing what the box holds. Callers pass what the box holds
   * MERGED with what came back (`takeBack`), never a bare give-back — so this
   * cannot replace anything the person typed. The refs move with the state,
   * synchronously, so an unmount before the next render saves what is shown.
   */
  const showDraft = useCallback(
    (next: ComposerDraft, { focus = true }: { focus?: boolean } = {}) => {
      displayValueRef.current = next.text;
      dictatedSpansRef.current = next.dictation ?? [];
      ledgerTextRef.current = next.text;
      fieldEditRef.current = null;
      freshPlainText.current = null;
      setDisplayValue(next.text);
      setValue(next.text);
      const images = pastedImagesOf(next.images);
      pastedImagesRef.current = images;
      setPastedImages(images);
      const parentIds = new Set(parentDroppedFilesRef.current.map((file) => file.id));
      const local = next.files.filter((file) => !parentIds.has(file.id));
      localDroppedFilesRef.current = local;
      setLocalDroppedFiles(local);
      if (next.text.trim()) setHasUserTyped(true);
      if (focus) textAreaRef.current?.focus();
      // A preview that was never read — an image handed back by path — is read
      // back from the file it names, as an annotation's is.
      for (const image of next.images) {
        if (image.dataUrl) continue;
        void window.electron
          ?.readTempImageAsBase64(image.filePath)
          .then(({ data, mimeType }) => {
            setPastedImages((current) =>
              current.map((candidate) =>
                candidate.id === image.id
                  ? { ...candidate, dataUrl: `data:${mimeType};base64,${data}`, isLoading: false }
                  : candidate
              )
            );
          })
          .catch(() => {
            setPastedImages((current) => current.filter((candidate) => candidate.id !== image.id));
          });
      }
    },
    [setLocalDroppedFiles]
  );

  /**
   * Merge a message this composer did not keep back into the box. A sent
   * chip-only `/bug` comes back trimmed; it is given its space back BEFORE the
   * merge (`composerTextOfSent`), since merged behind typed text it would no
   * longer be a bare `/bug` for anything to recognise.
   */
  const takeBack = useCallback(
    (returned: ComposerDraft): ComposerDraft => {
      const next = mergeComposerDraft(heldDraft(), {
        ...returned,
        text: composerTextOfSent(returned.text),
      });
      showDraft(next);
      return next;
    },
    [heldDraft, showDraft]
  );

  // A NEW chat's composer (and Home's): the draft under its key is where the box
  // lives between composers. The seed above is the way in. These are the way out
  // and the addressed way back.
  //
  // ⚠ SAVED ON EVERY CHANGE, never only on the way out. The composer that
  // replaces this one reads its seed while it RENDERS, and React renders the
  // replacement before it runs this one's unmount — splitting a pane, closing
  // the other half of a split, dragging a tab into a new pane all rebuild the
  // composer in one commit. A save made only at unmount therefore reached the
  // replacement one save late: measured in the production bundle, "PROD A PROD
  // B" came back as "PROD A", and a tab dragged before its first save arrived
  // empty. Layout effects, so the store is current before anything else can
  // render.
  //
  // Mounting under a key: anything written there since this composer read its
  // seed (a give-back landing between its render and its commit, or the composer
  // it replaced saving on its way out) is newer than the seed, so the box adopts
  // it instead of the save below writing the stale seed over it. Then listen for
  // give-backs, which land merged into whatever the box holds by then.
  useLayoutEffect(() => {
    if (!draftKey) return;
    if (composerDraftVersion(draftKey) !== draftVersionRef.current) {
      showDraft(readComposerDraft(draftKey) ?? EMPTY_COMPOSER_DRAFT, { focus: false });
      draftVersionRef.current = composerDraftVersion(draftKey);
    }
    const unsubscribe = subscribeComposerGiveBack(draftKey, (returned) => {
      draftVersionRef.current = saveComposerDraft(draftKey, takeBack(returned));
    });
    return () => {
      unsubscribe();
      // On the way out, only if nobody else has written here since this
      // composer last did: a composer must never put its older copy back over
      // a newer one. Every change was saved as it happened, so this matters only
      // for a change made and unmounted before it could commit.
      if (composerDraftVersion(draftKey) === draftVersionRef.current) {
        draftVersionRef.current = saveComposerDraft(draftKey, heldDraft());
      }
    };
  }, [draftKey, heldDraft, showDraft, takeBack]);

  useLayoutEffect(() => {
    if (!draftKey) return;
    // Declared after the mount effect above so a newer store copy is adopted
    // before this saves; `heldDraft` reads the refs that adoption just moved.
    if (composerDraftVersion(draftKey) !== draftVersionRef.current) return;
    draftVersionRef.current = saveComposerDraft(draftKey, heldDraft());
  }, [draftKey, heldDraft, displayValue, pastedImages, localDroppedFiles, droppedFiles]);

  // A message handed back to an EXISTING chat's composer by that chat's id
  // (`BaseChat.returnInitialMessageToComposer`). `composerRestoreIsFor` refuses
  // any restore that does not name this composer's own chat, so a composer with
  // no chat — a new tab's, Home's — can never be reached this way; and it is
  // merged, so text the person is typing here is never replaced by it. Its
  // attachments come back too: the detail names their files.
  useEffect(() => {
    const handler = (e: Event) => {
      const detail = (e as CustomEvent<unknown>).detail;
      if (!composerRestoreIsFor(detail, sessionId)) return;
      const stamp = Date.now();
      takeBack({
        text: detail.value ?? '',
        images: (detail.attachments ?? [])
          .filter((attachment) => attachment.kind === 'image' && attachment.path)
          .map((attachment, index) => ({
            id: `restored-${stamp}-${index}`,
            filePath: attachment.path,
            dataUrl: '',
          })),
        files: [],
      });
    };
    window.addEventListener(RESTORE_CHAT_INPUT_EVENT, handler);
    return () => window.removeEventListener(RESTORE_CHAT_INPUT_EVENT, handler);
  }, [sessionId, takeBack]);

  const currentModelAcceptsMimeType = useCallback(
    (mimeType: string) =>
      currentModelSupportsVision &&
      Boolean(mimeType) &&
      mimeTypeAllowed(currentModelSupportedInputMimeTypes, mimeType),
    [currentModelSupportedInputMimeTypes, currentModelSupportsVision]
  );

  const canUploadDroppedImage = useCallback(
    (file: DroppedFile) =>
      currentModelSupportsVision &&
      file.isImage &&
      currentModelAcceptsMimeType(file.type) &&
      file.canUploadAsImage === true &&
      !file.error &&
      !file.isLoading &&
      Boolean(file.stagedPath),
    [currentModelAcceptsMimeType, currentModelSupportsVision]
  );

  const canSendDroppedFileAsPath = useCallback(
    (file: DroppedFile) =>
      Boolean(file.sourcePath || file.path) &&
      !file.isLoading &&
      (!file.isImage || !canUploadDroppedImage(file)),
    [canUploadDroppedImage]
  );

  const canSendDroppedFile = useCallback(
    (file: DroppedFile) => canUploadDroppedImage(file) || canSendDroppedFileAsPath(file),
    [canSendDroppedFileAsPath, canUploadDroppedImage]
  );

  // Stable identities: these are pure functions of their argument, so memoising
  // with an empty dep list keeps the useCallback at the bottom of this component
  // from re-creating on every render.
  const droppedFilePath = useCallback((file: DroppedFile) => file.sourcePath || file.path, []);
  const droppedImageAttachmentPath = useCallback(
    (file: DroppedFile) => file.stagedPath || file.path,
    []
  );

  const handleRemoveDroppedFile = (idToRemove: string) => {
    // Remove from local dropped files
    setLocalDroppedFiles((prev) => prev.filter((file) => file.id !== idToRemove));

    // If it's from parent, call the parent's callback
    if (onFilesProcessed && droppedFiles.some((file) => file.id === idToRemove)) {
      onFilesProcessed();
    }
  };

  const handleRemovePastedImage = (idToRemove: string) => {
    const imageToRemove = pastedImages.find((img) => img.id === idToRemove);
    if (imageToRemove?.filePath) {
      window.electron.deleteTempFile(imageToRemove.filePath);
    }
    setPastedImages((currentImages) => currentImages.filter((img) => img.id !== idToRemove));
  };

  const handleRetryImageSave = async (imageId: string) => {
    const imageToRetry = pastedImages.find((img) => img.id === imageId);
    if (!imageToRetry || !imageToRetry.dataUrl) return;

    // Set the image to loading state
    setPastedImages((prev) =>
      prev.map((img) => (img.id === imageId ? { ...img, isLoading: true, error: undefined } : img))
    );

    try {
      const result = await window.electron.saveDataUrlToTemp(imageToRetry.dataUrl, imageId);
      setPastedImages((prev) =>
        prev.map((img) =>
          img.id === result.id
            ? { ...img, filePath: result.filePath, error: result.error, isLoading: false }
            : img
        )
      );
    } catch (err) {
      console.error('Error retrying image save:', err);
      setPastedImages((prev) =>
        prev.map((img) =>
          img.id === imageId
            ? { ...img, error: COMPOSER_COPY.imageErrors.saveFailed, isLoading: false }
            : img
        )
      );
    }
  };

  const autoFocusAtMountRef = useRef(autoFocus);
  useEffect(() => {
    // Pane remounts and StrictMode replay must leave a retained terminal's caret alone.
    if (autoFocusAtMountRef.current && textAreaRef.current && !isTerminalFocused()) {
      textAreaRef.current.focus();
    }
  }, []);

  // Load model limits from the API
  const getModelLimits = async () => {
    try {
      const response = await read('model-limits', false);
      if (response) {
        // The response is already parsed, no need for JSON.parse
        return response as ModelLimit[];
      }
    } catch (err) {
      console.error('Error fetching model limits:', err);
    }
    return [];
  };

  // Helper function to find model limit using pattern matching
  const findModelLimit = (modelName: string, modelLimits: ModelLimit[]): number | null => {
    if (!modelName) return null;
    const matchingLimit = modelLimits.find((limit) =>
      modelName.toLowerCase().includes(limit.pattern.toLowerCase())
    );
    return matchingLimit ? matchingLimit.context_limit : null;
  };

  // Load providers and get current model's token limit. `refreshCatalog` asks the
  // daemon for a new catalog whatever the cache holds (a local model's window after a turn).
  const loadProviderDetails = async (refreshCatalog = false) => {
    // Only the newest lookup may settle the window, checked after every await.
    // The composer mounts before the chat's row names its binding (run 1
    // measures the app's selected model, run 2 the chat's pinned one), a person
    // can change model twice quickly, and the Ollama branch of
    // `liveContextWindow` waits on the daemon's `/api/show` probe of
    // `OLLAMA_HOST`, up to 15 s against a host that drops packets. An older run
    // that finishes later is about a model this chat is no longer bound to, and
    // the footer ring draws whatever window is marked loaded.
    const request = ++tokenLimitRequestRef.current;
    const current = () => request === tokenLimitRequestRef.current;
    // The model this lookup answers for, from the render that started it.
    const forModel = contextModel;
    const settle = (limit: number, loaded: boolean) => {
      if (!current()) return;
      setTokenLimit(limit);
      setIsTokenLimitLoaded(loaded);
      setTokenLimitModel(forModel);
    };
    // Whether a provider catalog has already named this model's window, so a
    // later fetch that names nothing (a failed one reads as an empty catalog)
    // cannot replace it with a guess.
    let fromCatalog = false;
    try {
      // Reset token limit loaded state
      setIsTokenLimitLoaded(false);

      // Get current model and provider first to avoid unnecessary provider fetches
      //
      // Issue #56 Gate B: THIS CHAT's binding wins over the app's global
      // selection. A private chat pinned to Versa was measuring its usage
      // against whatever public model the app happened to be pointed at —
      // measured at "969.9k of 1M" for a turn that ran on a different model
      // entirely. When nothing is pinned, or the pin names what is already
      // selected, this resolves to exactly what it always did.
      const selected = await getCurrentModelAndProvider();
      if (!current()) return;
      const model = effectiveModel?.model ?? selected.model;
      const provider = effectiveModel?.provider ?? selected.provider;
      if (!model || !provider) {
        // No model is bound, so there is no context window to report. Leaving
        // the 128k default in place while announcing it as LOADED is what made
        // the onboarding gauge read "128k of 128k tokens remaining" beside a
        // chip correctly saying no model was chosen — a precise figure for a
        // model that does not exist. Zero is what the gauge renders its empty
        // state from.
        settle(0, false);
        return;
      }
      // A decision chat draws no context ring (each message is asked on its
      // own), so there is no window to look up.
      if (isDecisionProvider(provider)) {
        settle(0, false);
        return;
      }

      // Local models (Llama Server, Ollama): the real context window is a
      // property of the running server, not of the model's name. Prefer it over
      // any static catalog/default so the gauge matches what the agent works
      // with; only when the server has not said does the static logic below run.
      const live = await liveContextWindow(provider, model);
      if (!current()) return;
      if (live !== null) {
        settle(live, true);
        return;
      }

      // First, check predefined models from environment (highest priority)
      const predefinedModels = getPredefinedModelsFromEnv();
      const predefinedModel = predefinedModels.find((m) => m.name === model);
      if (predefinedModel?.context_limit) {
        settle(predefinedModel.context_limit, true);
        return;
      }

      // The provider catalog. The app holds one cached copy (`ConfigContext`),
      // and the window is drawn from THAT the moment it names the model: from
      // the copy already in hand, or from the copy landing while this lookup's
      // own fetch is still out.
      //
      // Measured on a full reload of an open chat (2026-11-05): about a dozen
      // components fetch the catalog in the first 1.5 s while the cache is
      // empty, Chromium serialises identical GETs to one URL, and the daemon
      // takes about 0.8 s per answer. Waiting on its own fetch put this lookup
      // last in that line, so the ring appeared 11 to 24 s after load, while
      // the app's catalog had named the window at about 2 s.
      const takeCatalog = (catalog: readonly ProviderDetails[] | undefined): boolean => {
        const limit = catalogContextLimit(catalog, provider, model);
        if (limit === null || !current()) return false;
        fromCatalog = true;
        settle(limit, true);
        return true;
      };
      const named = takeCatalog(providersListRef.current);
      catalogWaitRef.current = takeCatalog;
      let providers: ProviderDetails[];
      try {
        // ⚠ Not a new catalog on every mount. The composer remounts on every tab
        // switch (`key={tabKey}`), and a forced read here sent one
        // `/config/providers` per switch, each paying the daemon's per-provider
        // probes and queueing behind the page's other requests (2026-12-07: 28 to
        // 40 requests per chat open). A cache that names the model is refreshed
        // only once it is older than `CATALOG_REUSE_MS` or a write has passed
        // since; one that does not name it is asked again, shared with any other
        // composer asking in the same second.
        providers = await getProviders(
          refreshCatalog ? true : { maxAgeMs: named ? CATALOG_REUSE_MS : CATALOG_UNNAMED_REUSE_MS }
        );
      } finally {
        if (catalogWaitRef.current === takeCatalog) catalogWaitRef.current = null;
      }
      if (!current()) return;
      // The fresher answer wins. One that names nothing keeps a window a catalog
      // already named (a stale window is bad, an erased one is worse) and,
      // with nothing named, falls back as it always has.
      if (takeCatalog(providers) || fromCatalog) return;

      // Fallback: Use pattern matching logic if no exact model match was found
      const modelLimit = await getModelLimits();
      const fallbackLimit = findModelLimit(model as string, modelLimit);
      if (fallbackLimit !== null) {
        settle(fallbackLimit, true);
        return;
      }

      // If no match found, use the default model limit
      settle(TOKEN_LIMIT_DEFAULT, true);
    } catch (err) {
      console.error('Error loading providers or token limit:', err);
      // Set default limit on error, unless a catalog already named the window.
      if (!fromCatalog) settle(TOKEN_LIMIT_DEFAULT, true);
    }
  };

  // Initial load and refresh when model changes — including when a turn reports
  // that this chat is pinned to a different one (issue #56 Gate B).
  useEffect(() => {
    loadProviderDetails();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentModel, currentProvider, effectiveModel?.provider, effectiveModel?.model]);

  // The app's cached catalog landed or moved: a lookup still waiting on its own
  // fetch reads it now. It only settles; it never starts a fetch, so a cache
  // refresh cannot set off another one.
  useEffect(() => {
    catalogWaitRef.current?.(providersList);
  }, [providersList]);

  useEffect(() => {
    const previous = previousGaugeChatStateRef.current;
    previousGaugeChatStateRef.current = chatState;
    const provider = effectiveModel?.provider ?? currentProvider;
    // Ollama can lower its automatic window after the runner's first load.
    if (
      chatState === ChatState.Idle &&
      previous !== ChatState.Idle &&
      (provider === 'ollama' || provider === 'llamacpp')
    ) {
      void loadProviderDetails(true);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chatState, currentProvider, effectiveModel?.provider]);

  // Cleanup effect for component unmount - prevent memory leaks
  useEffect(() => {
    return () => {
      // Clear any pending timeouts from image processing
      //
      // A composer with a draft key does NOT delete its staged images on the
      // way out: they are in its draft (saved as they were staged) and the
      // composer that shows that key next needs the files. The draft's owner
      // deletes them when the tab is gone (`retainTabComposerDrafts`).
      if (!draftKeyRef.current) {
        setPastedImages((currentImages) => {
          currentImages.forEach((img) => {
            if (img.filePath) {
              try {
                window.electron.deleteTempFile(img.filePath);
              } catch (error) {
                console.error('Error deleting temp file:', error);
              }
            }
          });
          return [];
        });
      }

      // Clear all tracked timeouts
      // eslint-disable-next-line react-hooks/exhaustive-deps
      const timeouts = timeoutRefsRef.current;
      timeouts.forEach((timeoutId) => {
        window.clearTimeout(timeoutId);
      });
      timeouts.clear();
    };
  }, []);

  // Immediate function to update actual value - no debounce for better responsiveness
  const updateValue = React.useCallback((value: string) => {
    setValue(value);
  }, []);

  // Issue #65 — the composer's two views of one string.
  //
  // `displayValue` stays the whole message, reference tags included, because
  // every other seam in this component already carries it: draft save/restore,
  // the `?prompt=` deep link, history navigation, the queue, steering, submit.
  // Holding references in their own state would mean teaching each of those
  // about them, and each one missed is a reference the user attached and the
  // agent never sees.
  //
  // What the *textarea* binds to is the body — the message with the tags taken
  // out — so the user never sees ~45 characters of XML where they typed a
  // sentence. The tags come back as chips in the row above it. `composerRefs` is
  // the parse, so a chip on screen is always a reference the agent resolves.
  const { body: composerBody, refs: composerRefs } = useMemo(
    () => splitComposerText(displayValue),
    [displayValue]
  );
  // The body's own split: a leading `/bug ` is drawn as a chip in the rail, and
  // the textarea binds to the PROSE after it (`utils/composerCommand.ts`). The
  // message keeps the command at its start, where the daemon reads it, so this
  // is presentation only. Every textarea offset is a prose offset.
  const { command: composerCommand, prose: composerProse } = useMemo(
    () => splitLeadingCommand(composerBody),
    [composerBody]
  );

  const setComposerText = useCallback(
    (next: string) => {
      freshPlainText.current = null;
      setDisplayValue(next);
      updateValue(next);
    },
    [updateValue]
  );

  /** Replace the body, keeping whatever references are attached. */
  const setComposerBody = useCallback(
    (body: string) => setComposerText(joinComposerText(body, composerRefs)),
    [composerRefs, setComposerText]
  );

  /**
   * Replace what the textarea shows, keeping the command chip and the references.
   *
   * With no chip, prose that starts with `/bug ` becomes the body as is, and the
   * split claims it: that is how typing `/bug ` converts to the chip.
   */
  const setComposerProse = useCallback(
    (prose: string) => setComposerBody(joinLeadingCommand(composerCommand, prose)),
    [composerCommand, setComposerBody]
  );

  /** The chip's ×, and Backspace at the start of the prose: the prose stays. */
  const handleRemoveCommand = useCallback(() => {
    setComposerBody(composerProse);
    textAreaRef.current?.focus();
  }, [composerProse, setComposerBody]);

  const handleRemoveReference = useCallback(
    (index: number) => {
      setComposerText(removeComposerRefAt(displayValue, index));
      textAreaRef.current?.focus();
    },
    [displayValue, setComposerText]
  );

  // ---- Questions (a2ui/askPane.ts) ------------------------------------------
  //
  // The composer holds the answers to one short question as a row above the card, or **Continue**.
  // While the agent waits, what is typed here is the answer.
  const asked = useSyncExternalStore(
    askPane?.host.subscribe ?? noQuestions,
    askPane?.host.current ?? noQuestion
  );
  const waitingAsk = asked?.waiting ? asked : undefined;
  const chipsAsk = asked && askPane?.host.place(asked.key) === 'composer' ? asked : undefined;
  const isDraftEmpty =
    displayValue === '' &&
    !pastedImages.length &&
    !allDroppedFiles.length &&
    !queuedMessages.length;
  const answersRef = useRef<AnswerChipsHandle>(null);
  const composerRef = useRef<HTMLDivElement>(null);
  const focusField = () => textAreaRef.current?.focus();
  React.useImperativeHandle(
    askPane?.seat,
    () => {
      const isEmpty = () =>
        displayValueRef.current === '' &&
        !pastedImagesRef.current.length &&
        !localDroppedFilesRef.current.length &&
        !parentDroppedFilesRef.current.length &&
        !queuedMessagesRef.current.length;
      return {
        isEmpty,
        isFree: () =>
          isEmpty() &&
          !!composerRef.current?.isConnected &&
          composerRef.current.offsetWidth >= ANSWERS_MIN_WIDTH &&
          !composerRef.current.closest('[inert],[hidden]'),
        focus: () => textAreaRef.current?.focus(),
      };
    },
    []
  );

  // ---- Dictation (DD-60 to DD-63, DD-71) ------------------------------------
  //
  // The microphone left of Send, the chord in the field, and the three submit
  // gates. Its key is the draft key, so text that arrives after this composer
  // unmounts goes into the stored draft; a composer without one gets a key of
  // its own and drops it. This component renders only when the composer's
  // dictation activity changes, never per chunk or per second.
  const dictationKey = draftKey ?? `composer:${anonymousReasoningDraftKey}`;
  const composerProseRef = useRef(composerProse);
  composerProseRef.current = composerProse;
  const setComposerProseRef = useRef(setComposerProse);
  setComposerProseRef.current = setComposerProse;
  const composerCommandRef = useRef(composerCommand);
  composerCommandRef.current = composerCommand;
  const isComposingRef = useRef(isComposing);
  isComposingRef.current = isComposing;
  const draftDecisionSettingsRef = useRef(draftDecisionSettings);
  draftDecisionSettingsRef.current = draftDecisionSettings;
  const dictationTarget = (): DictationTarget => {
    const field = textAreaRef.current;
    const prose = composerProseRef.current;
    const at = Math.min(field?.selectionStart ?? prose.length, prose.length);
    const context = dictationContext(prose.slice(0, at));
    const withContext = context ? { context } : {};
    if (sessionId) {
      return {
        target_kind: 'chat',
        ...withContext,
        ...(sessionIncarnation
          ? { session_id: sessionId, session_incarnation: sessionIncarnation }
          : {}),
      };
    }
    // Home and a new tab: the daemon judges the tier the new chat's bind would
    // produce, from the tab's own pick when it has one (DD-30), with the decision
    // models its draft names, which the start will carry (DR-33).
    const draftModels = draftDecisionModels(draftDecisionSettingsRef.current);
    return {
      target_kind: 'new_chat',
      ...(effectiveModel
        ? { new_chat_provider: effectiveModel.provider, new_chat_model: effectiveModel.model }
        : {}),
      ...(draftModels.length > 0
        ? { new_chat_decision_models: streamDecisionModels(draftModels) }
        : {}),
      ...withContext,
    };
  };
  const dictation = useDictationComposer({
    key: dictationKey,
    textAreaRef,
    storesDraft: !!draftKey,
    target: dictationTarget,
    setByState: (value, caret) => {
      setComposerProseRef.current(value);
      setHasUserTyped(true);
      requestAnimationFrame(() => {
        const field = textAreaRef.current;
        if (field && document.activeElement === field) field.setSelectionRange(caret, caret);
      });
    },
    isComposing: () => isComposingRef.current,
    draftPrefix: () => joinLeadingCommand(composerCommandRef.current, '').length,
    onInserted: (event) => {
      if (event.path !== 'draft') {
        const prefix = joinLeadingCommand(composerCommandRef.current, '').length;
        const before = joinComposerText(
          joinLeadingCommand(composerCommandRef.current, event.before),
          splitComposerText(displayValueRef.current).refs
        );
        const recorded = recordComposerDictation(
          dictatedSpansRef.current,
          before,
          { start: event.anchor.start + prefix, end: event.anchor.end + prefix },
          event.transcript.text,
          {
            recordId: event.streamId ?? crypto.randomUUID(),
            raw: event.transcript.raw_text,
            changes: event.transcript.changes,
            model: event.transcript.model,
            biasScope: event.transcript.bias_scope,
          }
        );
        dictatedSpansRef.current = recorded.dictation;
        ledgerTextRef.current = recorded.text;
      }
      setHasUserTyped(true);
      if (event.transcript.bias_scope === 'private') markPrivateDraft(dictationKey);
    },
    isEmpty: () => !composerProseRef.current,
    // MSG-INSERT-LOST and the one-time fn note show here with their own actions.
    showsDictationNotes: true,
  });
  const dictationHoldsComposer = dictation.available && dictation.holdsComposer;
  // Every change to the prose moves the anchor of a dictation that will still
  // put text here (typing while recording, a recalled message, a give-back).
  const lastDictatedProseRef = useRef(composerProse);
  useLayoutEffect(() => {
    const before = lastDictatedProseRef.current;
    lastDictatedProseRef.current = composerProse;
    if (before === composerProse || isDictationInserting(dictationKey)) return;
    const field = textAreaRef.current;
    const caret = field && document.activeElement === field ? field.selectionEnd : undefined;
    noteDictationEdit(dictationKey, before, composerProse, caret);
  }, [composerProse, dictationKey]);
  // The private draft flag goes when the draft is sent or emptied: the box and
  // the stored draft both empty. The box alone is not enough on a remount. Text
  // dictated while no composer was mounted is written to the stored draft, and
  // flagged there (`dictationSession.ts`); a box that has not adopted that copy
  // yet (a write between this composer's render and its commit) shows the older,
  // emptier seed for one render, and must not clear the flag for it. Every
  // change the box makes is saved before this runs (the layout effects above).
  useEffect(() => {
    if (displayValue.trim()) return;
    if (draftKey && readComposerDraft(draftKey)?.text.trim()) return;
    clearPrivateDraft(dictationKey);
  }, [displayValue, dictationKey, draftKey]);
  // The first focus that follows the mount is a sign of interest; the mount's
  // own autofocus is not, so mounting a composer sends no status request.
  const dictationFocusArmedRef = useRef(false);
  useEffect(() => {
    dictationFocusArmedRef.current = true;
  }, []);

  // MSG-PRIVATE-DRAFT (DD-71): a draft holding text dictated with private terms
  // eligible asks before it leaves for a chat whose model is not known to be
  // private, judged by the bound provider's instance tier, never a declared one.
  // The three exits that hand text to a model (send, queue, steer) all pass here.
  const [privateDraftAsk, setPrivateDraftAsk] = useState<{
    model: string;
    proceed: () => void;
  } | null>(null);
  const privateDraftBypassRef = useRef(false);
  const runPastPrivateDraft = (proceed: () => void) => {
    privateDraftBypassRef.current = true;
    try {
      proceed();
    } finally {
      privateDraftBypassRef.current = false;
    }
  };
  const askPrivateDraftFirst = (proceed: () => void): boolean => {
    if (privateDraftBypassRef.current || !isPrivateDraft(dictationKey)) return false;
    const provider = effectiveModel?.provider ?? currentProvider;
    const model = effectiveModel?.model ?? currentModel ?? provider ?? '';
    void (async () => {
      let tier: 'public' | 'private' | undefined;
      try {
        const rows = await getProviders(false);
        tier = readResolvedProviderTier(rows.find((row) => row.name === provider));
      } catch {
        tier = undefined;
      }
      if (tier === 'private') runPastPrivateDraft(proceed);
      // Named as the chip names it (T1 F2).
      else setPrivateDraftAsk({ model: modelDisplayName(model), proceed });
    })();
    return true;
  };

  const handleChange = (evt: React.ChangeEvent<HTMLTextAreaElement>) => {
    const val = evt.target.value;
    let cursorPosition = evt.target.selectionStart;

    // `/bug ` typed at the start of a box with no chip yet becomes the chip, and
    // the textarea loses the command's characters. React would leave the caret
    // at the end of the new value, so put it back where the user was typing.
    const converted = composerCommand ? null : splitLeadingCommand(val);
    const shown = converted?.command ? converted.prose : val;
    if (converted?.command) {
      cursorPosition = Math.max(0, cursorPosition - (val.length - shown.length));
      const caret = cursorPosition;
      setTimeout(() => textAreaRef.current?.setSelectionRange(caret, caret), 0);
    }

    if (!isDictationInserting(dictationKey)) {
      const next = joinComposerText(joinLeadingCommand(composerCommand, val), composerRefs);
      fieldEditRef.current = {
        text: next,
        caret: cursorPosition + joinLeadingCommand(composerCommand, '').length,
      };
    }
    const fresh =
      evt.nativeEvent.isTrusted &&
      !isDictationInserting(dictationKey) &&
      (!displayValue || freshPlainText.current === displayValue) &&
      !composerCommand &&
      !converted?.command &&
      composerRefs.length === 0;
    setComposerProse(val);
    freshPlainText.current = fresh ? val : null;
    setHasUserTyped(true);
    // Dictated text opens no menu: a spoken "@" is a word (DD-63 step 5).
    if (isDictationInserting(dictationKey)) return;
    // The textarea's offsets are prose offsets, and so is everything the mention
    // popover computes from them.
    checkForMentionOrSlash(shown, cursorPosition, evt.target);
  };

  const checkForMentionOrSlash = (
    text: string,
    cursorPosition: number,
    textArea: HTMLTextAreaElement
  ) => {
    // A decision chat offers no `/` or `@` list (R1-4): a decision model reads
    // the text and nothing else, so no skill, extension, knowledge base, file or
    // command in either list does anything there (`/compact` only answers that
    // there is nothing to compact, and it still does when typed out).
    if (decisionChat) {
      setMentionPopover((prev) => (prev.isOpen ? { ...prev, isOpen: false } : prev));
      return;
    }
    const beforeCursor = text.slice(0, cursorPosition);
    const lastAtIndex = beforeCursor.lastIndexOf('@');
    let lastSlashIndex = -1;
    for (
      let index = beforeCursor.lastIndexOf('/');
      index >= 0;
      index = beforeCursor.lastIndexOf('/', index - 1)
    ) {
      if (index === 0 || /\s/.test(beforeCursor[index - 1])) {
        lastSlashIndex = index;
        break;
      }
    }
    const triggerIndex = Math.max(lastAtIndex, lastSlashIndex);

    if (triggerIndex === -1) {
      setMentionPopover((prev) => ({ ...prev, isOpen: false }));
      return;
    }

    const trigger = beforeCursor[triggerIndex];
    const query = beforeCursor.slice(triggerIndex + 1);
    // A `/` query with a further `/` is a path, such as `/Users/me/notes.md`, not a command
    // name: it opens no command list (W1-03). An `@` query may still name a folder.
    if (query.includes(' ') || query.includes('\n') || (trigger === '/' && query.includes('/'))) {
      setMentionPopover((prev) => ({ ...prev, isOpen: false }));
      return;
    }

    setMentionPopover((prev) => ({
      ...prev,
      isOpen: true,
      // The list opens above the whole card from the text's left edge, never
      // from the field's own top, which sits inside the card (V2-R5-2).
      position: mentionMenuAnchor(textArea),
      query,
      mentionStart: triggerIndex,
      selectedIndex: 0, // Reset selection when query changes
      isSlashCommand: trigger === '/',
      // filteredFiles will be populated by the MentionPopover component
    }));
  };

  const handlePaste = async (evt: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const files = Array.from(evt.clipboardData.files || []);
    const clipboardImages = files.filter((file) => file.type.startsWith('image/'));
    const imageFiles = clipboardImages.filter((file) => currentModelAcceptsMimeType(file.type));
    const unsupportedImages = clipboardImages.filter(
      (file) => !currentModelAcceptsMimeType(file.type)
    );

    if (clipboardImages.length === 0) return;

    // If the active model does not support vision, ignore image pastes and
    // let the browser handle any plain-text content in the clipboard.
    if (!currentModelSupportsVision) return;

    if (unsupportedImages.length > 0) {
      evt.preventDefault();
      setPastedImages((prev) => [
        ...prev,
        {
          id: `error-${Date.now()}`,
          dataUrl: '',
          isLoading: false,
          error: `This model cannot accept ${unsupportedImages
            .map((file) => file.type || 'this image type')
            .join(', ')} as image input.`,
        },
      ]);

      const timeoutId = setTimeout(() => {
        setPastedImages((prev) => prev.filter((img) => !img.id.startsWith('error-')));
        timeoutRefsRef.current.delete(timeoutId);
      }, 5000);
      timeoutRefsRef.current.add(timeoutId);

      if (imageFiles.length === 0) return;
    }

    // Check if adding these images would exceed the limit
    if (pastedImages.length + imageFiles.length > MAX_IMAGES_PER_MESSAGE) {
      // Show error message to user
      setPastedImages((prev) => [
        ...prev,
        {
          id: `error-${Date.now()}`,
          dataUrl: '',
          isLoading: false,
          error: `Cannot paste ${imageFiles.length} image(s). Maximum ${MAX_IMAGES_PER_MESSAGE} images per message allowed. Currently have ${pastedImages.length}.`,
        },
      ]);

      // Remove the error message after 5 seconds with cleanup tracking
      const timeoutId = setTimeout(() => {
        setPastedImages((prev) => prev.filter((img) => !img.id.startsWith('error-')));
        timeoutRefsRef.current.delete(timeoutId);
      }, 5000);
      timeoutRefsRef.current.add(timeoutId);

      return;
    }

    evt.preventDefault();

    // Process each image file
    const newImages: PastedImage[] = [];

    for (const file of imageFiles) {
      // Check individual file size before processing
      if (file.size > MAX_IMAGE_SIZE_MB * 1024 * 1024) {
        const errorId = `error-${Date.now()}-${Math.random().toString(36).substring(2, 9)}`;
        newImages.push({
          id: errorId,
          dataUrl: '',
          isLoading: false,
          error: `Image too large (${Math.round(file.size / (1024 * 1024))}MB). Maximum ${MAX_IMAGE_SIZE_MB}MB allowed.`,
        });

        // Remove the error message after 5 seconds with cleanup tracking
        const timeoutId = setTimeout(() => {
          setPastedImages((prev) => prev.filter((img) => img.id !== errorId));
          timeoutRefsRef.current.delete(timeoutId);
        }, 5000);
        timeoutRefsRef.current.add(timeoutId);

        continue;
      }

      const imageId = `img-${Date.now()}-${Math.random().toString(36).substring(2, 9)}`;

      // Add the image with loading state
      newImages.push({
        id: imageId,
        dataUrl: '',
        isLoading: true,
      });

      // Process the image asynchronously
      const reader = new FileReader();
      reader.onload = async (e) => {
        const dataUrl = e.target?.result as string;
        if (dataUrl) {
          try {
            await validateImageDataUrl(dataUrl);
          } catch {
            setPastedImages((prev) =>
              prev.map((img) =>
                img.id === imageId
                  ? {
                      ...img,
                      dataUrl: '',
                      error: COMPOSER_COPY.imageErrors.undecodable,
                      isLoading: false,
                    }
                  : img
              )
            );
            return;
          }

          setPastedImages((prev) =>
            prev.map((img) => (img.id === imageId ? { ...img, dataUrl, isLoading: true } : img))
          );

          try {
            const result = await window.electron.saveDataUrlToTemp(dataUrl, imageId);
            setPastedImages((prev) =>
              prev.map((img) =>
                img.id === result.id
                  ? { ...img, filePath: result.filePath, error: result.error, isLoading: false }
                  : img
              )
            );
          } catch (err) {
            console.error('Error saving pasted image:', err);
            setPastedImages((prev) =>
              prev.map((img) =>
                img.id === imageId
                  ? { ...img, error: COMPOSER_COPY.imageErrors.saveFailed, isLoading: false }
                  : img
              )
            );
          }
        }
      };
      reader.onerror = () => {
        console.error('Failed to read image file:', file.name);
        setPastedImages((prev) =>
          prev.map((img) =>
            img.id === imageId
              ? { ...img, error: COMPOSER_COPY.imageErrors.unreadable, isLoading: false }
              : img
          )
        );
      };
      reader.readAsDataURL(file);
    }

    // Add all new images to the existing list
    setPastedImages((prev) => [...prev, ...newImages]);
  };

  // Handlers for composition events, which are crucial for proper IME behavior
  const handleCompositionStart = () => {
    setIsComposing(true);
  };

  const handleCompositionEnd = () => {
    setIsComposing(false);
  };

  const handleHistoryNavigation = (evt: React.KeyboardEvent<HTMLTextAreaElement>) => {
    const isUp = evt.key === 'ArrowUp';
    const isDown = evt.key === 'ArrowDown';

    // Only handle up/down keys with Cmd/Ctrl modifier
    if ((!isUp && !isDown) || !(evt.metaKey || evt.ctrlKey) || evt.altKey || evt.shiftKey) {
      return;
    }

    // Only prevent history navigation if the user has actively typed something
    // This allows history navigation when text is populated from history or other sources
    // but prevents it when the user is actively editing text
    if (hasUserTyped && displayValue.trim() !== '') {
      return;
    }

    evt.preventDefault();

    // Get global history once to avoid multiple calls
    const globalHistory = LocalMessageStorage.getRecentMessages() || [];

    // Save current input if we're just starting to navigate history
    if (historyIndex === -1) {
      setSavedInput(displayValue || '');
      setIsInGlobalHistory(commandHistory.length === 0);
    }

    // Determine which history we're using
    const currentHistory = isInGlobalHistory ? globalHistory : commandHistory;
    let newIndex = historyIndex;
    let newValue = '';

    // Handle navigation
    if (isUp) {
      // Moving up through history
      if (newIndex < currentHistory.length - 1) {
        // Still have items in current history
        newIndex = historyIndex + 1;
        newValue = currentHistory[newIndex];
      } else if (!isInGlobalHistory && globalHistory.length > 0) {
        // Switch to global history
        setIsInGlobalHistory(true);
        newIndex = 0;
        newValue = globalHistory[newIndex];
      }
    } else {
      // Moving down through history
      if (newIndex > 0) {
        // Still have items in current history
        newIndex = historyIndex - 1;
        newValue = currentHistory[newIndex];
      } else if (isInGlobalHistory && commandHistory.length > 0) {
        // Switch to chat history
        setIsInGlobalHistory(false);
        newIndex = commandHistory.length - 1;
        newValue = commandHistory[newIndex];
      } else {
        // Return to original input
        newIndex = -1;
        newValue = savedInput;
      }
    }

    // Update display if we have a new value
    if (newIndex !== historyIndex) {
      freshPlainText.current = null;
      setHistoryIndex(newIndex);
      if (newIndex === -1) {
        setDisplayValue(savedInput || '');
        setValue(savedInput || '');
      } else {
        // History holds sent messages, trimmed: a chip-only `/bug` is stored
        // as a bare `/bug` and comes back as the chip it was sent as.
        const recalled = composerTextOfSent(newValue || '');
        setDisplayValue(recalled);
        setValue(recalled);
      }
      // Reset hasUserTyped when we populate from history
      setHasUserTyped(false);
    }
  };

  // Models PR 4, decision 8: a message holding a provider key shape waits for the person's
  // Send anyway, on every way the composer sends what it holds: Send and Enter, the queue a
  // send joins while a turn runs, and a steer (Cmd/Ctrl+Enter). The text they allowed is
  // remembered, so a changed message asks again, and Send anyway repeats the send it held
  // (`keyPasteHeldSteerRef` says whether that was a steer).
  const [keyPasteWarning, setKeyPasteWarning] = useState<string | null>(null);
  const keyPasteAllowedRef = useRef<string | null>(null);
  const keyPasteHeldSteerRef = useRef(false);
  useEffect(() => {
    setKeyPasteWarning(null);
  }, [displayValue]);

  /** True, with the warning raised, when `text` holds a key shape the person has not allowed. */
  const holdForKeyShape = useCallback((text: string, steering: boolean): boolean => {
    const shape = apiKeyShapeIn(text);
    if (shape && keyPasteAllowedRef.current !== text) {
      keyPasteHeldSteerRef.current = steering;
      setKeyPasteWarning(shape);
      return true;
    }
    keyPasteAllowedRef.current = null;
    setKeyPasteWarning(null);
    return false;
  }, []);

  // Helper function to handle interruption and queue logic when loading
  // Every path that stops a running turn goes through `stopAck.trigger` rather
  // than calling `onStop` directly, so the hard interrupt is confirmed the same
  // way no matter which control fired it (the Stop button, "Stop and Send" on a
  // queued message, or a typed interruption phrase).
  const stopAck = useStopAcknowledgement(onStop);

  const handleInterruptionAndQueue = () => {
    if (!isLoading || !hasSubmittableContent) {
      return false;
    }
    // A queued message is sent later without the composer, so its key shape is asked now.
    if (holdForKeyShape(displayValue.trim(), false)) {
      return true;
    }

    const imageAttachments: UserAttachment[] = currentModelSupportsVision
      ? [
          ...pastedImages
            .filter((img) => img.filePath && !img.error && !img.isLoading)
            .map((img) => ({ path: img.filePath as string, kind: 'image' as const })),
          ...allDroppedFiles
            .filter(canUploadDroppedImage)
            .map((file) => ({ path: droppedImageAttachmentPath(file), kind: 'image' as const })),
        ]
      : [];
    const ownedTempAttachmentPaths = currentModelSupportsVision
      ? [
          ...pastedImages
            .filter((img) => img.filePath && !img.error && !img.isLoading)
            .map((img) => img.filePath as string),
          ...allDroppedFiles
            .filter(canUploadDroppedImage)
            .flatMap((file) => (file.stagedPath ? [file.stagedPath] : [])),
        ]
      : [];
    const droppedFilePaths = allDroppedFiles.filter(canSendDroppedFileAsPath).map(droppedFilePath);

    let contentToQueue = displayValue.trim();
    if (droppedFilePaths.length > 0) {
      const pathsString = droppedFilePaths.join(' ');
      contentToQueue = contentToQueue ? `${contentToQueue} ${pathsString}` : pathsString;
    }

    // The prose again, for the same reason as the /diverge check: "stop" is an
    // interruption whether or not the user also left a skill attached, and the
    // detector's short-input branch would not see it past 45 characters of tag.
    const interruptionMatch = detectInterruption(composerBody.trim());

    if (interruptionMatch && interruptionMatch.shouldInterrupt) {
      setLastInterruption(interruptionMatch.matchedText);
      void stopAck.trigger(true);
      queuePausedRef.current = true;

      // For interruptions, we need to queue the message to be sent after the stop completes
      // rather than trying to send it immediately while the system is still loading
      const interruptionMessage = {
        id: Date.now().toString() + Math.random().toString(36).substr(2, 9),
        content: contentToQueue,
        attachments: imageAttachments,
        ownedTempAttachmentPaths,
        timestamp: Date.now(),
      };

      keepQueuedDictation(
        interruptionMessage,
        mapDictatedSpans(releaseComposerText('queue'), displayValue, contentToQueue)
      );
      // Add the interruption message to the front of the queue so it gets sent first
      setQueuedMessages((prev) => [interruptionMessage, ...prev]);

      setDisplayValue('');
      setValue('');
      setPastedImages([]);
      if (onFilesProcessed && droppedFiles.length > 0) {
        onFilesProcessed();
      }
      if (localDroppedFiles.length > 0) {
        setLocalDroppedFiles([]);
      }
      return true;
    }

    const newMessage = {
      id: Date.now().toString() + Math.random().toString(36).substr(2, 9),
      content: contentToQueue,
      attachments: imageAttachments,
      ownedTempAttachmentPaths,
      timestamp: Date.now(),
    };
    keepQueuedDictation(
      newMessage,
      mapDictatedSpans(releaseComposerText('queue'), displayValue, contentToQueue)
    );
    setQueuedMessages((prev) => {
      const newQueue = [...prev, newMessage];
      // If adding to an empty queue, reset the paused state
      if (prev.length === 0) {
        queuePausedRef.current = false;
        setLastInterruption(null);
      }
      return newQueue;
    });
    setDisplayValue('');
    setValue('');
    setPastedImages([]);
    if (onFilesProcessed && droppedFiles.length > 0) {
      onFilesProcessed();
    }
    if (localDroppedFiles.length > 0) {
      setLocalDroppedFiles([]);
    }
    return true;
  };

  // --- BR-61: soft interrupt ("steer") ---------------------------------------
  // Hand a message to the turn that is *already running* instead of queueing it
  // until the turn ends (the default) or stopping the agent outright: the server
  // queues it on the agent, which injects it at its next loop boundary, so no
  // in-flight tool work is thrown away. Text only — a soft interrupt has no
  // attachment channel, so anything with images/files takes the normal path.

  // A fresh view of `isLoading` for callbacks that resolve after an await (the
  // value closed over at click time is stale by the time the POST answers).
  const isLoadingRef = useRef(isLoading);
  useEffect(() => {
    isLoadingRef.current = isLoading;
  }, [isLoading]);

  /**
   * Is a steer on the table at all — is a turn running with a steer path bound?
   *
   * Kept separate from {@link canSteer} so `MessageQueue` still learns that a
   * turn IS running on a surface that cannot steer it: it needs that to know
   * whether its SD-8 note has anything to explain. An undefined
   * `onSteerMessage` means both "no turn" and "cannot steer" otherwise, and the
   * note would appear over an idle agent.
   */
  const steerApplies = Boolean(onSteer) && isLoading;

  /**
   * May THIS surface actually steer? (SD-8.)
   *
   * `steerUnavailableReason()` is non-null exactly on a browser-served session,
   * where `userActionHeaders()` has no `X-User-Action` to send and the daemon's
   * `steer_refusal` admits nothing else — so the POST is refused on every
   * daemon, every time. Measured on a real `biorouter serve` 2026-09-12: both
   * clicks of "Add now" posted `/interrupt` and both took a 403 whose body
   * nothing rendered.
   *
   * Gating here rather than on the refusal is what keeps the Cmd/Ctrl+Enter
   * chord and its tooltip line honest too: a shortcut advertised as "adds it to
   * the running turn" that instead queues the message is the same silent lie in
   * a second place.
   */
  const canSteer = steerApplies && !steerUnavailableReason();

  // Never drop the user's words: if the steer was refused (the turn ended in the
  // meantime) send the text now, or re-queue it if a turn is somehow running.
  const sendOrQueueText = useCallback(
    (content: string, spans: DictatedSpan[] = []) => {
      const message = {
        id: Date.now().toString() + Math.random().toString(36).substr(2, 9),
        content,
        attachments: [],
        timestamp: Date.now(),
      };
      keepQueuedDictation(message, spans);
      if (queueDisposedRef.current) {
        // The steer was answered after this composer went away.
        handBackQueuedMessage(queueKeyRef.current, queueDraftKeyRef.current, message);
        return;
      }
      if (isLoadingRef.current) {
        setQueuedMessages((prev) => [...prev, message]);
        return;
      }
      // Via the queue-aware send, so that "never drop the user's words" also
      // survives a submit that REFUSES the text: it lands back in the queue
      // rather than nowhere.
      offerQueuedMessage(message);
    },
    [offerQueuedMessage]
  );

  const steerText = useCallback(
    (
      content: string,
      putBack?: () => boolean,
      spans: DictatedSpan[] = [],
      onTaken?: () => void
    ) => {
      if (!onSteer) return;
      void onSteer(content).then((accepted) => {
        if (accepted) {
          // The agent echoes the steer back as a user message on the live stream
          // once it consumes it, so nothing is appended to the transcript here.
          LocalMessageStorage.addMessage(content);
          postCorrectionObservations(spans, sessionId ?? undefined);
          onTaken?.();
        } else if (!putBack?.()) {
          sendOrQueueText(content, spans);
        }
      });
    },
    [onSteer, sendOrQueueText, sessionId]
  );

  /** Cmd/Ctrl+Enter while a turn runs: steer with whatever is in the composer. */
  const handleSteerFromComposer = useCallback((): boolean => {
    // A steer reaches the model as plain words, so a command waits for its own turn.
    if (!canSteer || composerCommand) return false;
    const text = displayValue.trim();
    if (!text || pastedImages.length > 0 || allDroppedFiles.length > 0) {
      return false;
    }
    if (holdForKeyShape(text, true)) {
      return true;
    }
    steerText(text, undefined, mapDictatedSpans(releaseComposerText('steer'), displayValue, text));
    setDisplayValue('');
    setValue('');
    return true;
  }, [
    canSteer,
    composerCommand,
    displayValue,
    pastedImages.length,
    allDroppedFiles.length,
    steerText,
    releaseComposerText,
    holdForKeyShape,
  ]);

  /**
   * While the agent waits for an answer, typed words are the answer. They join the running turn
   * first, and the question ends only once they are taken: refused, they come back to the field and
   * the question still waits. This goes before the queue, where "no" or "wait" would stop the turn.
   */
  const answerWithTypedWords = (): boolean => {
    const text = displayValue.trim();
    if (!waitingAsk || !canSteer || !text || pastedImages.length || allDroppedFiles.length) {
      return false;
    }
    if (STARTS_WITH_COMMAND.test(text)) return false;
    if (holdForKeyShape(text, true)) return true;
    const typed = displayValue;
    const released = releaseComposerText('steer');
    const putBack = () => {
      if (queueDisposedRef.current) return false;
      takeBack({ text: typed, dictation: released, images: [], files: [] });
      return true;
    };
    steerText(text, putBack, mapDictatedSpans(released, typed, text), waitingAsk.skip);
    setDisplayValue('');
    setValue('');
    focusField();
    return true;
  };

  /** BR-61: send a queued message into the running turn without stopping it. */
  const handleSteerMessage = (messageId: string) => {
    const index = queuedMessages.findIndex((msg) => msg.id === messageId);
    const messageToSteer = queuedMessages[index];
    if (!messageToSteer || !canSteer) return;

    setQueuedMessages((prev) => prev.filter((msg) => msg.id !== messageId));
    // D5: a steer the daemon refuses while a turn is still running goes back
    // where it was in the queue, not to the back of it — "Add now" on the
    // first of three rows must not quietly make it the last.
    steerText(
      messageToSteer.content,
      () => {
        if (!isLoadingRef.current) return false;
        setQueuedMessages((prev) => {
          if (prev.some((msg) => msg.id === messageToSteer.id)) return prev;
          const next = [...prev];
          next.splice(Math.min(index, next.length), 0, messageToSteer);
          return next;
        });
        return true;
      },
      readQueuedDictation(messageToSteer)
    );
  };

  /**
   * Cmd/Ctrl+Enter with an EMPTY composer: steer the front of the queue — the
   * keyboard equivalent of its "Add now" button.
   *
   * The composer must be empty of everything, not merely of text. A composer
   * holding images or dropped files cannot steer (a soft interrupt has no
   * attachment channel), and quietly sending a QUEUED message instead would be
   * the chord doing something the user did not ask for. It does nothing there.
   *
   * Eligibility is the button's own: `canSteer`, `canSteerMessage`, and not
   * mid-edit — the row's button is disabled while its editor is open, and the
   * user can click into the composer with that editor still open, so without
   * this the chord would steer the row out from under the edit in progress.
   */
  const handleSteerNextQueuedMessage = (): boolean => {
    if (!canSteer) return false;
    if (displayValue.trim() || pastedImages.length > 0 || allDroppedFiles.length > 0) {
      return false;
    }
    const next = queuedMessages[0];
    if (!next || !canSteerMessage(next) || editingMessageIdRef.current === next.id) {
      return false;
    }
    handleSteerMessage(next.id);
    return true;
  };

  /**
   * Nothing to send TO. Reachable since "Explore Biorouter first →" — the app
   * renders with no provider bound, and the composer owes the user the reason
   * at the moment they try to send rather than the daemon's own error toast a
   * round trip later.
   */
  const noModelConfigured = hasNoModelConfigured(
    modelConfigStatus,
    effectiveModel?.provider ?? currentProvider
  );

  // One row, one meaning: a question's answers, or else Continue. The row keeps its place while
  // something is typed, so the transcript above does not move with the first letter.
  const offersContinue =
    !asked && !!askPane && !!canContinue && !isLoading && !submissionBlocked && !noModelConfigured;
  const showsAnswers = (!!chipsAsk || offersContinue) && isDraftEmpty;
  // Set by the press itself: a second one can come before the chat has started to answer. Over once
  // it has, or when the word came back to the draft unsent.
  const continued = useRef(false);
  const canPressContinue = offersContinue && isDraftEmpty;
  useLayoutEffect(() => {
    if (!canPressContinue) continued.current = false;
  }, [canPressContinue]);

  // Why a chat whose Crew access lapsed cannot send, for Enter to say instead of doing nothing.
  const crewHold = useCrewComposerHold(sessionId);

  const hasCrewCommandExtras =
    composerRefs.length > 0 || pastedImages.length > 0 || allDroppedFiles.length > 0;
  const isCrewNavigationCommand = splitComposerText(displayValue).body.trim() === '/crew';
  const openCrew = useCallback(() => {
    if (hasCrewCommandExtras) {
      toastWarning({
        title: COMPOSER_COPY.toasts.crewDraftKept.title,
        msg: COMPOSER_COPY.toasts.crewDraftKept.message,
      });
      return;
    }
    // A chat with no session yet (Home's composer, a new chat before its first send) has nothing
    // Crew could connect: navigating anyway dropped the chat and showed no connect offer, while
    // the Access tab's own instruction says to type /crew in the chat. Say what to do instead and
    // keep the draft, as /diverge does.
    if (!sessionId) {
      toastWarning({
        title: COMPOSER_COPY.toasts.crewStartFirst.title,
        msg: COMPOSER_COPY.toasts.crewStartFirst.message,
      });
      setMentionPopover((prev) => ({ ...prev, isOpen: false }));
      return;
    }
    releaseComposerText('drop');
    displayValueRef.current = '';
    setView('crew', { resumeSessionId: sessionId });
    setDisplayValue('');
    setValue('');
    setHasUserTyped(false);
    setMentionPopover((prev) => ({ ...prev, isOpen: false }));
  }, [hasCrewCommandExtras, sessionId, setView, setValue, releaseComposerText]);

  const canSubmit =
    !isLoading &&
    !noModelConfigured &&
    (displayValue.trim() ||
      (currentModelSupportsVision &&
        pastedImages.some((img) => img.filePath && !img.error && !img.isLoading)) ||
      allDroppedFiles.some(canSendDroppedFile));

  const performSubmit = useCallback(
    (directGesture: boolean) => {
      const validPastedImages = pastedImages.filter(
        (img) => img.filePath && !img.error && !img.isLoading
      );
      const validDroppedImages = allDroppedFiles.filter(canUploadDroppedImage);
      const validDroppedFiles = allDroppedFiles.filter(canSendDroppedFileAsPath);

      // Build structured image attachments (sent as content blocks, not path tokens)
      const imageAttachments: UserAttachment[] = [
        ...(currentModelSupportsVision
          ? validPastedImages.map((img) => ({
              path: img.filePath as string,
              kind: 'image' as const,
            }))
          : []),
        ...validDroppedImages.map((file) => ({
          path: droppedImageAttachmentPath(file),
          kind: 'image' as const,
        })),
      ];

      // Files that cannot or should not be uploaded still go into the text as paths.
      const nonImageFilePaths = validDroppedFiles.map(droppedFilePath);

      // Intercept the client-side /diverge command before it becomes a message.
      // It branches the current conversation instead of being sent to the agent.
      //
      // Matched against the prose, not the whole message: a reference is drawn
      // as a chip and is invisible in the textarea, so comparing the raw text
      // would let an attached chip silently defeat a command that is — to the
      // user, correctly — the only thing in the box.
      const trimmedCandidate = splitComposerText(displayValue).body.trim();
      if (trimmedCandidate === '/crew') {
        openCrew();
        return;
      }
      if (trimmedCandidate === DIVERGE_TRIGGER) {
        if (!sessionId) {
          toastWarning({
            title: COMPOSER_COPY.toasts.divergeStartFirst.title,
            msg: COMPOSER_COPY.toasts.divergeStartFirst.message,
          });
          return;
        }
        releaseComposerText('drop');
        void diverge(sessionId);
        setDisplayValue('');
        setValue('');
        setHasUserTyped(false);
        return;
      }

      let textToSend = displayValue.trim();

      if (holdForKeyShape(textToSend, false)) {
        return;
      }

      // Append non-image file paths to the text prompt
      if (nonImageFilePaths.length > 0) {
        const pathsString = nonImageFilePaths.join(' ');
        textToSend = textToSend ? `${textToSend} ${pathsString}` : pathsString;
      }

      if (textToSend || imageAttachments.length > 0) {
        if (displayValue.trim()) {
          LocalMessageStorage.addMessage(displayValue);
        } else if (nonImageFilePaths.length > 0) {
          LocalMessageStorage.addMessage(nonImageFilePaths.join(' '));
        }

        const released = releaseComposerText('send');
        const sentSpans = mapDictatedSpans(released, displayValue, textToSend);
        let acceptedSessionId = sessionId;
        const submitEvent = new CustomEvent('submit', {
          detail: {
            value: textToSend,
            attachments: imageAttachments,
            onAcceptedSession: (id: string) => {
              acceptedSessionId = id;
            },
          },
        }) as unknown as React.FormEvent;
        if (
          directGesture &&
          freshPlainText.current === displayValue &&
          textToSend === trimmedCandidate &&
          textToSend &&
          !textToSend.startsWith('/') &&
          pastedImages.length === 0 &&
          allDroppedFiles.length === 0 &&
          !decisionChat
        ) {
          directComposerSubmits.add(submitEvent);
        }
        freshPlainText.current = null;
        // R1-6: in a decision chat the message waits for the question typed just
        // before it to be stored, or the daemon gets a message with no question.
        // The composer still clears at once; a refusal hands the text back below.
        const submitted = decisionChat
          ? settleDecisionQuestion(sessionId).then(() => submitComposer(handleSubmit, submitEvent))
          : submitComposer(handleSubmit, submitEvent);

        // The composer wipes itself a few lines below, synchronously, before the
        // submit has said whether it took the message. When it did NOT — a
        // re-entrant send, a chat start that failed or was refused, a controller
        // with no session — the message is handed back. What goes back is the
        // box the person was looking at: `displayValue` (reference chips
        // included, dropped-file paths appended for the send not), the staged
        // images and the dropped files.
        //
        // HOW it goes back is the part that was wrong. It was a window-wide
        // `restore-chat-input` addressed by chat id, and a new chat has none, so
        // every new tab's composer in every pane took it — replacing what they
        // held (1.90.4, measured). Now a new chat's composer hands it to its own
        // TAB's draft, which reaches this composer or the one that replaces it
        // and nothing else; any other composer hands it back to itself.
        const unsent: ComposerDraft = {
          text: displayValue,
          ...(released.length ? { dictation: released } : {}),
          images: draftImagesOf(pastedImages),
          files: draftFilesOf(allDroppedFiles),
        };
        // Captured at the send: the message belongs to the key it was typed
        // under, whatever this composer has become when the answer arrives —
        // even unmounted, because the person went to Settings in the meantime.
        // The key is marked sending until then, which keeps its tab.
        const inFlight = draftKey ? beginComposerSend(draftKey) : null;
        void Promise.resolve(submitted).then(
          (accepted) => {
            if (accepted !== false) {
              inFlight?.settle();
              postCorrectionObservations(sentSpans, acceptedSessionId ?? undefined);
            } else if (inFlight) inFlight.giveBack(unsent);
            else takeBack(unsent);
          },
          () => {
            if (inFlight) inFlight.giveBack(unsent);
            else takeBack(unsent);
          }
        );

        // Auto-resume queue after sending a NON-interruption message (if it was paused due to interruption)
        if (
          queuePausedRef.current &&
          lastInterruption &&
          textToSend &&
          !detectInterruption(textToSend)
        ) {
          queuePausedRef.current = false;
          setLastInterruption(null);
        }

        // Read before the field empties: the ghost is drawn where the text was.
        playSendMotion(textAreaRef.current, splitComposerText(displayValue).body);
        setDisplayValue('');
        setValue('');
        setPastedImages([]);
        setHistoryIndex(-1);
        setSavedInput('');
        setIsInGlobalHistory(false);
        setHasUserTyped(false);

        // Clear both parent and local dropped files after processing
        if (onFilesProcessed && droppedFiles.length > 0) {
          onFilesProcessed();
        }
        if (localDroppedFiles.length > 0) {
          setLocalDroppedFiles([]);
        }

        // The message now belongs to the send, and `beginComposerSend` above
        // has already emptied the draft. The refs are cleared with the state,
        // not at the next render, because this composer can be unmounted before
        // that render and saves from them.
        displayValueRef.current = '';
        pastedImagesRef.current = [];
        localDroppedFilesRef.current = [];
        parentDroppedFilesRef.current = [];
        if (draftKey) draftVersionRef.current = composerDraftVersion(draftKey);
      }
    },
    [
      allDroppedFiles,
      canSendDroppedFileAsPath,
      canUploadDroppedImage,
      currentModelSupportsVision,
      decisionChat,
      displayValue,
      diverge,
      draftKey,
      droppedFilePath,
      droppedImageAttachmentPath,
      droppedFiles.length,
      handleSubmit,
      releaseComposerText,
      playSendMotion,
      lastInterruption,
      localDroppedFiles.length,
      onFilesProcessed,
      pastedImages,
      sessionId,
      openCrew,
      setLocalDroppedFiles,
      takeBack,
      holdForKeyShape,
    ]
  );

  const handleKeyDown = (evt: React.KeyboardEvent<HTMLTextAreaElement>) => {
    // Dictation's gestures come first: Enter while recording stops and inserts
    // and never sends, Escape cancels, and the chord toggles or holds (DD-62).
    if (dictation.handleKeyDown(evt)) return;
    // Navigation does not submit content, start a model, or grant access.
    if (
      evt.key === 'Enter' &&
      !evt.shiftKey &&
      !evt.altKey &&
      !isComposing &&
      isCrewNavigationCommand
    ) {
      evt.preventDefault();
      openCrew();
      return;
    }
    // Backspace at the very start of the prose takes the command chip, the way
    // it would take the character before the caret. Not with a selection: that
    // Backspace deletes the selected text.
    if (
      evt.key === 'Backspace' &&
      composerCommand &&
      !isComposing &&
      !evt.altKey &&
      !evt.metaKey &&
      !evt.ctrlKey &&
      evt.currentTarget.selectionStart === 0 &&
      evt.currentTarget.selectionEnd === 0
    ) {
      evt.preventDefault();
      handleRemoveCommand();
      return;
    }
    // If mention popover is open, handle arrow keys and enter
    if (mentionPopover.isOpen && !decisionChat && mentionPopoverRef.current) {
      if (evt.key === 'ArrowDown') {
        evt.preventDefault();
        const displayFiles = mentionPopoverRef.current.getDisplayFiles();
        const maxIndex = Math.max(0, displayFiles.length - 1);
        setMentionPopover((prev) => ({
          ...prev,
          selectedIndex: Math.min(prev.selectedIndex + 1, maxIndex),
        }));
        return;
      }
      if (evt.key === 'ArrowUp') {
        evt.preventDefault();
        setMentionPopover((prev) => ({
          ...prev,
          selectedIndex: Math.max(prev.selectedIndex - 1, 0),
        }));
        return;
      }
      if (evt.key === 'Enter') {
        // A list with nothing in it has nothing to pick: Enter closes it and goes on as Enter
        // does without it, so what was typed is sent (W1-03).
        if (mentionPopoverRef.current.getDisplayFiles().length === 0) {
          setMentionPopover((prev) => ({ ...prev, isOpen: false }));
        } else {
          evt.preventDefault();
          mentionPopoverRef.current.selectFile(mentionPopover.selectedIndex);
          return;
        }
      }
      if (evt.key === 'Tab') {
        const displayFiles = mentionPopoverRef.current.getDisplayFiles();
        if (displayFiles.length > 0) {
          evt.preventDefault();
          mentionPopoverRef.current.selectFile(
            displayFiles.length === 1 ? 0 : mentionPopover.selectedIndex
          );
          return;
        }
      }
      if (evt.key === 'Escape') {
        evt.preventDefault();
        setMentionPopover((prev) => ({ ...prev, isOpen: false }));
        return;
      }
    }

    // Up from the empty field goes to the answers above it. With Cmd or Ctrl it is history.
    if (
      evt.key === 'ArrowUp' &&
      showsAnswers &&
      !(evt.metaKey || evt.ctrlKey || evt.altKey || evt.shiftKey || isComposing)
    ) {
      evt.preventDefault();
      answersRef.current?.focus();
      return;
    }

    // Handle history navigation first
    handleHistoryNavigation(evt);

    if (evt.key === 'Enter') {
      // should not trigger submit on Enter if it's composing (IME input in progress) or shift/alt(option) is pressed
      if (evt.shiftKey || isComposing) {
        // Allow line break for Shift+Enter, or during IME composition
        return;
      }

      if (evt.altKey) {
        // The browser writes nothing for this one. Typed into the field, the line break lands at
        // the caret, can be undone, and reaches `handleChange` as Shift+Enter's does.
        evt.preventDefault();
        document.execCommand('insertText', false, '\n');
        return;
      }

      evt.preventDefault();

      const steering = evt.metaKey || evt.ctrlKey;
      if (askPrivateDraftFirst(() => latestEnterRef.current(steering))) return;
      sendFromEnter(steering, evt.nativeEvent.isTrusted && !evt.repeat && !steering);
    }
  };

  /** What Enter does once the private draft question, if any, has been answered. */
  const sendFromEnter = (steering: boolean, directGesture = false) => {
    if (answerWithTypedWords()) return;
    // BR-61: Cmd/Ctrl+Enter while a turn is running steers it — the message
    // reaches the model on its next step instead of waiting for the turn to end.
    if (steering) {
      if (handleSteerFromComposer()) {
        return;
      }
      // ...and with an EMPTY composer it steers the front of the queue: the
      // keyboard equivalent of the queue's own "Add now" button. One meaning
      // for one key — "send what I have into the running turn" — rather than
      // a second meaning that would depend on invisible state.
      if (handleSteerNextQueuedMessage()) {
        return;
      }
    }

    // Handle interruption and queue logic
    if (handleInterruptionAndQueue()) {
      return;
    }

    if (canSubmit && !submissionBlocked) {
      performSubmit(directGesture);
    } else if (canSubmit && submissionBlockedByOwner && crewHold) {
      toastWarning({ title: crewHold.title, msg: crewHold.message });
    }
  };
  // The newest closures, for a send the private draft question let through later.
  const latestEnterRef = useRef(sendFromEnter);
  latestEnterRef.current = sendFromEnter;

  // THE FORM SEND SUBMITS, named for THIS composer. Send sits outside the form
  // (it is the input line's sibling, not its child) and reaches it through the
  // `form` attribute, which the document resolves with an id lookup — and a
  // lookup for an id two elements share returns the FIRST. The id used to be the
  // literal `bior-chat-form`, so in a split every pane's Send submitted the LEFT
  // pane's form: measured on 1.90.4, the right-hand Send sent the left pane's
  // draft and never its own message. `useId` is unique within the window's one
  // React root, which is every composer a Send could be confused with.
  // `ChatInput.splitPaneSend.test.tsx`.
  const composerFormId = React.useId();

  const onFormSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    // Send is disabled while dictation holds the composer; a submit that reaches
    // the form anyway (an implicit submit, a stale click) is refused too.
    if (dictationHoldsComposer) return;
    if (isCrewNavigationCommand) {
      openCrew();
      return;
    }
    if (askPrivateDraftFirst(() => latestFormSubmitRef.current())) return;
    // requestSubmit() also emits a native submit event. The direct gesture is
    // the browser's trusted activation of this Send button.
    submitFromForm(e.type === 'click' && e.nativeEvent.isTrusted);
  };

  /** What the form's submit does once the private draft question has been answered. */
  const submitFromForm = (directGesture = false) => {
    if (answerWithTypedWords()) return;
    if (isLoading && hasSubmittableContent) {
      handleInterruptionAndQueue();
      return;
    }
    const canSubmit =
      !isLoading &&
      !submissionBlocked &&
      (displayValue.trim() ||
        (currentModelSupportsVision &&
          pastedImages.some((img) => img.filePath && !img.error && !img.isLoading)) ||
        allDroppedFiles.some(canSendDroppedFile));
    if (canSubmit) {
      performSubmit(directGesture);
    }
  };
  const latestFormSubmitRef = useRef(submitFromForm);
  latestFormSubmitRef.current = submitFromForm;

  const handleMentionItemSelect = (itemText: string) => {
    // Prose offsets: the popover's `mentionStart` was measured in the textarea.
    const beforeMention = composerProse.slice(0, mentionPopover.mentionStart);
    const afterMention = composerProse.slice(
      mentionPopover.mentionStart + 1 + mentionPopover.query.length
    );

    // The whole body, chip included, as the submit path reads it: behind a
    // `/bug` chip, `/crew` is part of the report and Enter sends it as one.
    if (
      joinLeadingCommand(composerCommand, `${beforeMention}${itemText}${afterMention}`).trim() ===
      '/crew'
    ) {
      openCrew();
      return;
    }

    // A chip command picked anywhere in the prose becomes the chip at the start
    // of the message, where the daemon reads it, and the `/bu…` the user typed
    // to find it disappears from the prose.
    const pickedCommand = chipCommandOfInsert(itemText);
    if (pickedCommand) {
      setComposerText(
        joinComposerText(
          joinLeadingCommand(pickedCommand, `${beforeMention}${afterMention}`),
          composerRefs
        )
      );
      setMentionPopover((prev) => ({ ...prev, isOpen: false }));
      textAreaRef.current?.focus();
      setTimeout(() => {
        textAreaRef.current?.setSelectionRange(beforeMention.length, beforeMention.length);
      }, 0);
      return;
    }

    // A picked resource is a reference, not prose: it goes to the chip rail and
    // the `@query` it replaced just disappears. Detected by running the inserted
    // text back through the real parser rather than by asking the popover what
    // kind of item it was — the parser is the same one the agent uses, so the
    // composer cannot draw a chip for something the agent would ignore.
    const inserted = findRefTags(itemText);
    const isReference = inserted.length === 1 && inserted[0].raw === itemText.trim();

    const nextProse = `${beforeMention}${isReference ? '' : itemText}${afterMention}`;
    const nextText = joinComposerText(joinLeadingCommand(composerCommand, nextProse), composerRefs);
    setComposerText(
      isReference
        ? appendComposerRef(nextText, inserted[0].kind, inserted[0].value, inserted[0].label)
        : nextText
    );
    setMentionPopover((prev) => ({ ...prev, isOpen: false }));
    textAreaRef.current?.focus();

    // Set cursor position after the inserted file path
    setTimeout(() => {
      if (textAreaRef.current) {
        const newCursorPosition = beforeMention.length + (isReference ? 0 : itemText.length);
        textAreaRef.current.setSelectionRange(newCursorPosition, newCursorPosition);
      }
    }, 0);
  };

  const hasSubmittableContent =
    displayValue.trim() ||
    (currentModelSupportsVision &&
      pastedImages.some((img) => img.filePath && !img.error && !img.isLoading)) ||
    allDroppedFiles.some(canSendDroppedFile);
  const isAnyImageLoading = pastedImages.some((img) => img.isLoading);
  const isAnyDroppedFileLoading = allDroppedFiles.some((file) => file.isLoading);

  const hasPastedImageAttachments = pastedImages.some(
    (img) => img.filePath && !img.error && !img.isLoading
  );

  const visionMismatch = !currentModelSupportsVision && hasPastedImageAttachments;

  const isSubmitButtonDisabled =
    !isCrewNavigationCommand &&
    (noModelConfigured ||
      !hasSubmittableContent ||
      isAnyImageLoading ||
      isAnyDroppedFileLoading ||
      chatState === ChatState.RestartingAgent ||
      submissionBlocked ||
      visionMismatch ||
      dictationHoldsComposer);

  useLayoutEffect(() => {
    let focusFrame: number | undefined;
    const unsubscribe = onQuotedText(
      sessionId,
      (quote) => {
        const field = textAreaRef.current;
        if (
          !field?.isConnected ||
          field.readOnly ||
          field.disabled ||
          submissionBlocked ||
          decisionChat ||
          dictationHoldsComposer ||
          isComposing ||
          privateDraftAsk ||
          keyPasteWarning ||
          chatState === ChatState.LoadingConversation ||
          chatState === ChatState.RestartingAgent
        ) {
          throw new Error('Wait until this composer is ready before attaching selected text.');
        }
        const current = splitComposerText(displayValueRef.current);
        const next = joinComposerText(current.body, [...current.refs, quoteReference(quote)]);
        displayValueRef.current = next;
        setHasUserTyped(true);
        setComposerText(next);
        if (focusFrame !== undefined) cancelAnimationFrame(focusFrame);
        focusFrame = requestAnimationFrame(() => {
          if (
            field.isConnected &&
            field === textAreaRef.current &&
            displayValueRef.current === next &&
            !field.closest('[data-active-group="false"],[inert],[hidden]')
          ) {
            field.focus();
          }
        });
      },
      () => textAreaRef.current,
      quoteScope
    );
    return () => {
      unsubscribe();
      if (focusFrame !== undefined) cancelAnimationFrame(focusFrame);
    };
  }, [
    sessionId,
    quoteScope,
    setComposerText,
    submissionBlocked,
    decisionChat,
    dictationHoldsComposer,
    isComposing,
    privateDraftAsk,
    keyPasteWarning,
    chatState,
  ]);

  const sendButtonRef = useRef<HTMLButtonElement>(null);
  React.useImperativeHandle(answerEditor, () => {
    const writableField = () => {
      const field = textAreaRef.current;
      if (
        !field?.isConnected ||
        field.readOnly ||
        field.disabled ||
        field.closest('[data-active-group="false"],[inert],[hidden]') ||
        privateDraftAsk ||
        keyPasteWarning ||
        submissionBlocked ||
        dictationHoldsComposer ||
        decisionChat ||
        isComposing
      )
        return null;
      return field;
    };

    // The inline editor reviews one message. It cannot authorize a draft,
    // attachment, paused queue, command or pending private confirmation.
    const canSubmitAlone = (expected: string) => {
      const field = writableField();
      return (
        !!field &&
        !noModelConfigured &&
        chatState !== ChatState.LoadingConversation &&
        chatState !== ChatState.RestartingAgent &&
        displayValueRef.current === expected &&
        displayValue === expected &&
        field.value === expected &&
        !pastedImagesRef.current.length &&
        !localDroppedFilesRef.current.length &&
        !parentDroppedFilesRef.current.length &&
        !isPrivateDraft(dictationKey) &&
        !queuedMessagesRef.current.length &&
        !editingMessageIdRef.current &&
        !queuePausedRef.current &&
        !retryingQueuedOffersRef.current.size &&
        !pendingQueuedOfferIdsRef.current.size &&
        !(draftKey && !isLoading && isComposerSending(draftKey)) &&
        !(isLoading && detectInterruption(expected)?.shouldInterrupt)
      );
    };
    return {
      sessionId,
      sessionIncarnation,
      canSubmitAlone,
      requestSubmit(expected: string) {
        const field = textAreaRef.current;
        const button = sendButtonRef.current;
        if (
          !expected ||
          !canSubmitAlone(expected) ||
          !field?.form ||
          !button?.isConnected ||
          button.disabled ||
          button.form !== field.form ||
          typeof field.form.requestSubmit !== 'function'
        )
          return false;
        field.form.requestSubmit(button);
        return true;
      },
      append: (text: string) => {
        const field = writableField();
        if (!field) return false;
        const { body, refs } = splitComposerText(displayValueRef.current);
        // A follow-up must never supply arguments to a pending command.
        if (/^\s*\/[^\s/]+(?:\s|$)/.test(body)) return false;
        const prefix = body.length ? body + '\n\n' : '';
        const next = joinComposerText(prefix + text, refs);
        displayValueRef.current = next;
        setHasUserTyped(true);
        setComposerText(next);
        field.focus();
        requestAnimationFrame(() => {
          if (
            field === textAreaRef.current &&
            document.activeElement === field &&
            displayValueRef.current === next
          ) {
            field.setSelectionRange(prefix.length, prefix.length);
          }
        });
        return true;
      },
      swap: (old: string, text: string) => {
        const field = writableField();
        if (!field) return false;
        const { body, refs } = splitComposerText(displayValueRef.current);
        if (/^\s*\/[^\s/]+(?:\s|$)/.test(body)) return false;
        const swapped = swapParagraph(body, old, text);
        if (swapped === undefined) return false;
        const next = joinComposerText(swapped, refs);
        displayValueRef.current = next;
        setHasUserTyped(true);
        setComposerText(next);
        field.focus();
        return true;
      },
    };
  });

  // Queue management functions - no storage persistence, only in-memory
  const handleRemoveQueuedMessage = (messageId: string) => {
    if (continuationQueuedMessageIdRef.current === messageId) {
      continuationQueuedMessageIdRef.current = null;
      void onAbandonContinuation?.();
    }
    const removed = queuedMessagesRef.current.find((message) => message.id === messageId);
    if (removed) deleteOwnedTempAttachments([removed]);
    setQueuedMessages((prev) => prev.filter((msg) => msg.id !== messageId));
  };

  const handleClearQueue = () => {
    if (continuationQueuedMessageIdRef.current) {
      continuationQueuedMessageIdRef.current = null;
      void onAbandonContinuation?.();
    }
    deleteOwnedTempAttachments(queuedMessagesRef.current);
    setQueuedMessages([]);
    queuePausedRef.current = false;
    setLastInterruption(null);
  };

  const handleReorderMessages = (reorderedMessages: QueuedMessage[]) => {
    setQueuedMessages(reorderedMessages);
  };

  const handleEditMessage = (messageId: string, newContent: string) => {
    setQueuedMessages((prev) =>
      prev.map((msg) => {
        if (msg.id !== messageId) return msg;
        const next = { ...msg, content: newContent };
        keepQueuedDictation(
          next,
          mapComposerDictation(readQueuedDictation(msg), msg.content, newContent, true)
        );
        return next;
      })
    );
  };

  const stopAndSendPendingRef = useRef(new Set<string>());
  const handleStopAndSend = (messageId: string) => {
    const messageToSend = queuedMessages.find((msg) => msg.id === messageId);
    if (!messageToSend || stopAndSendPendingRef.current.has(messageId)) return;

    // A paused queue can outlive the turn that created it. In that idle state
    // there is no exact generation to cancel (and guessing one would violate
    // the Stop barrier), so this action is simply an immediate, ordinary send.
    if (!isLoading) {
      stopAndSendPendingRef.current.add(messageId);
      setQueuedMessages((prev) => prev.filter((msg) => msg.id !== messageId));
      offerQueuedMessage(messageToSend);
      stopAndSendPendingRef.current.delete(messageId);
      return;
    }

    // Keep the row in the queue until the server confirms the previous turn's
    // slot is free. The queue remains the visible owner of the user's words.
    stopAndSendPendingRef.current.add(messageId);
    const wasPaused = queuePausedRef.current;
    queuePausedRef.current = true;
    // The pause is this control's, not the person's: a queue parked while it is
    // held goes back to the chat as it was before.
    pausedBeforeStopAndSendRef.current = wasPaused;
    // Own the future lease before asking for it. Removal, Clear, and unmount
    // can now revoke this exact queued replacement while the cancel barrier is
    // still on the wire; the delayed acknowledgement below observes that
    // revocation and abandons the lease instead of orphaning it Live.
    continuationQueuedMessageIdRef.current = messageId;

    void stopAck.trigger(true).then((stopped) => {
      stopAndSendPendingRef.current.delete(messageId);
      pausedBeforeStopAndSendRef.current = null;
      if (!stopped) {
        if (continuationQueuedMessageIdRef.current === messageId) {
          continuationQueuedMessageIdRef.current = null;
        }
        queuePausedRef.current = wasPaused;
        toastWarning({
          title: COMPOSER_COPY.toasts.queued.title,
          msg: COMPOSER_COPY.toasts.queued.notStopped,
        });
        return;
      }

      if (continuationQueuedMessageIdRef.current !== messageId) {
        void onAbandonContinuation?.();
        queuePausedRef.current = wasPaused;
        return;
      }
      setQueuedMessages((prev) => prev.filter((msg) => msg.id !== messageId));
      offerQueuedMessage(messageToSend);
      queuePausedRef.current = wasPaused;
    });
  };

  const handleResumeQueue = () => {
    queuePausedRef.current = false;
    setLastInterruption(null);
    if (!isLoading && queuedMessages.length > 0) {
      const nextMessage = queuedMessages[0];
      offerQueuedMessage(nextMessage);
      setQueuedMessages((prev) => {
        const newQueue = prev.filter((msg) => msg.id !== nextMessage.id);
        // If queue becomes empty after processing, clear the paused state
        if (newQueue.length === 0) {
          queuePausedRef.current = false;
          setLastInterruption(null);
        }
        return newQueue;
      });
    }
  };

  // #44: the working dir is choosable only while the chat is completely empty
  // (pre-session #39 path included); the first message locks it for the
  // session's lifetime. Prefer the authoritative lock from BaseChat (hydration-
  // and failed-submit-aware); fall back to the transcript length for callers
  // that do not track session metadata.
  const workingDirIsLocked = workingDirLocked ?? messagesLength > 0;

  const compactNow = () => {
    handleSubmit(
      new CustomEvent('submit', {
        detail: { value: MANUAL_COMPACT_TRIGGER },
      }) as unknown as React.FormEvent
    );
  };

  /** A file picked from the `+` menu goes down exactly the path a drop does. */
  const attachPickedFiles = (files: FileList) => {
    void handleLocalDrop({
      preventDefault: () => {},
      stopPropagation: () => {},
      dataTransfer: { files, getData: () => '' },
    } as unknown as React.DragEvent<HTMLDivElement>);
    textAreaRef.current?.focus();
  };

  /**
   * `@` or `/` at the caret, with the menu it opens, as if typed. The caret is a
   * prose offset, so the trigger goes into the prose after a `/bug` chip.
   */
  const insertTrigger = (trigger: ComposerTrigger) => {
    const textArea = textAreaRef.current;
    const start = textArea?.selectionStart ?? composerProse.length;
    const end = textArea?.selectionEnd ?? start;
    const before = composerProse.slice(0, start);
    // A command only opens at the start of a word.
    const insert = `${before && !/\s$/.test(before) ? ' ' : ''}${trigger}`;
    const nextProse = `${before}${insert}${composerProse.slice(end)}`;
    const caret = before.length + insert.length;
    setComposerProse(nextProse);
    setHasUserTyped(true);
    setTimeout(() => {
      const current = textAreaRef.current;
      if (!current) return;
      current.focus();
      current.setSelectionRange(caret, caret);
      checkForMentionOrSlash(nextProse, caret, current);
    }, 0);
  };

  /**
   * The composer card. The footer's folder card hangs above it, so a card a
   * hover opened never covers the draft, `+` or Tools.
   */
  const composerCardRef = useRef<HTMLDivElement>(null);

  /**
   * "Switch model" in the vision notice opens the model chip's own menu, so the
   * fix is one choice away and nothing navigates.
   */
  const modelSlotRef = useRef<HTMLDivElement>(null);
  const openModelMenu = () => {
    const slot = modelSlotRef.current;
    const trigger =
      slot?.querySelector<HTMLButtonElement>('[data-testid="model-chip"]') ??
      slot?.querySelector<HTMLButtonElement>('button[aria-haspopup]');
    if (!trigger) return;
    trigger.focus();
    // A menu trigger opens on Enter; a popover trigger opens on click. Ask the
    // first way, and fall back to the second if nothing opened.
    trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    requestAnimationFrame(() => {
      if (trigger.isConnected && trigger.getAttribute('aria-expanded') !== 'true') trigger.click();
    });
  };

  // Escape stops the answer, a draft in the box or not. The draft stays.
  useStopKey({
    running: isWorking,
    composer: composerRef,
    field: textAreaRef,
    busy: () => isComposing || dictationHoldsComposer || (mentionPopover.isOpen && !decisionChat),
    stop: () => void stopAck.trigger(false),
  });

  // The one place Send and Stop swap. Stop shows only for a running turn; a
  // chat that is still being created or loaded shows Send with a spinner.
  const isStarting = chatState === ChatState.LoadingConversation && !hasSubmittableContent;
  const showStop = isLoading && !hasSubmittableContent && !isStarting;
  // While dictation holds the composer, the reason is the microphone's own
  // ("Finish dictating first" or "Transcribing…"), read by a component of its own
  // so the stop renders nothing here.
  const sendTooltipText = isStarting
    ? sessionId
      ? COMPOSER_COPY.send.loading
      : COMPOSER_COPY.send.starting
    : isAnyImageLoading
      ? COMPOSER_COPY.send.waitingForImages
      : isAnyDroppedFileLoading
        ? COMPOSER_COPY.send.processingFiles
        : chatState === ChatState.RestartingAgent
          ? COMPOSER_COPY.send.restarting
          : usagePaused
            ? USAGE_LIMIT_COPY.sendPaused
            : COMPOSER_COPY.send.tooltip;
  const sendTooltip: React.ReactNode = dictationHoldsComposer ? (
    <DictationHoldReason dictationKey={dictationKey} />
  ) : (
    sendTooltipText
  );

  const steerKey = keyOf('turn.steer');
  const sendOrStop = showStop ? (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          onClick={() => void stopAck.trigger(false)}
          // 32×32, matching Send exactly: the two swap in place as a turn
          // starts and ends.
          size="default"
          shape="round"
          // The agent waits for the person, so Stop is not the thing to press.
          variant={waitingAsk ? 'secondary' : undefined}
          className={cn('flex-shrink-0', stopAck.acknowledged && 'scale-90')}
          data-testid="chat-stop-button"
          data-stop-acknowledged={stopAck.acknowledged}
          aria-label={
            stopAck.acknowledged ? COMPOSER_COPY.stop.labelAcknowledged : COMPOSER_COPY.stop.label
          }
        >
          <Stop size={16} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>
        {stopAck.acknowledged
          ? COMPOSER_COPY.stop.tooltipAcknowledged
          : `${COMPOSER_COPY.stop.tooltip} · ${keyOf('turn.stop')}`}
      </TooltipContent>
    </Tooltip>
  ) : (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="flex-shrink-0">
          <Button
            ref={sendButtonRef}
            type="submit"
            onClick={(event) => {
              if (event.nativeEvent.isTrusted) onFormSubmit(event);
            }}
            // Its OWN composer's form, see `composerFormId`.
            form={composerFormId}
            size="default"
            shape="round"
            // Quiet at rest, accent when armed: the same 32×32 box, so the
            // swap moves no pixels, only the fill and the ink.
            variant={isSubmitButtonDisabled ? 'secondary' : 'default'}
            disabled={isSubmitButtonDisabled || isStarting}
            aria-label={COMPOSER_COPY.send.label}
            aria-busy={isStarting || undefined}
            // `data-armed` is the empty-to-written change: the arrow settles in
            // on the spring as Send turns accent (`.br-composer-send`, composer.css).
            data-armed={!isSubmitButtonDisabled && !isStarting ? 'true' : undefined}
            className={cn(
              'br-composer-send',
              (isSubmitButtonDisabled || isStarting) && 'cursor-not-allowed disabled:opacity-100'
            )}
          >
            {isStarting ? (
              <Spinner size={16} />
            ) : (
              <span ref={sendMotion.glyphRef} className="br-composer-send__glyph">
                <ArrowUp className="size-4" />
              </span>
            )}
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent>
        <p>{sendTooltip}</p>
        {/* The steer chord, named only while a turn is running and plain Enter
            would queue this message instead. The tooltip's own ink: muted ink
            on the inverse ground is too faint to read. */}
        {canSteer &&
          !composerCommand &&
          !waitingAsk &&
          !isAnyImageLoading &&
          !isAnyDroppedFileLoading &&
          steerKey && <p>{COMPOSER_COPY.send.steerHint(steerKey)}</p>}
      </TooltipContent>
    </Tooltip>
  );

  return (
    // A ONE-LINE CARD AND ONE FOOTER LINE (owner, 2026-11-13). The card holds
    // what is being written: the queue ahead of it, its notices, its chips, and
    // then ONE row, `+` (attach, mention, commands and the tool lists), the text,
    // the microphone and Send. Under it, one muted footer line says where the
    // agent works, which model answers and what the chat has used.
    //
    // The drop target is the WRAPPER, so a file dropped on the footer still
    // attaches.
    <div
      ref={composerRef}
      className="relative flex w-full flex-col gap-1"
      data-drop-zone="true"
      data-drag-active={isDraggingOver ? 'true' : 'false'}
      onDrop={handleLocalDrop}
      onDragEnter={handleLocalDragEnter}
      onDragOver={handleLocalDragOver}
      onDragLeave={handleLocalDragLeave}
    >
      {(chipsAsk || offersContinue) && (
        <div className="br-composer-answers" inert={!isDraftEmpty}>
          <AnswerChips
            key={chipsAsk?.key ?? 'continue'}
            ref={answersRef}
            label={chipsAsk?.title}
            options={chipsAsk?.options ?? [COMPOSER_COPY.continueAnswer]}
            choose={(label) => {
              focusField();
              if (chipsAsk) chipsAsk.choose(label);
              else if (!continued.current) continued.current = askPane?.send(label) ?? false;
            }}
            skip={
              chipsAsk?.skip
                ? () => {
                    focusField();
                    chipsAsk.skip?.();
                  }
                : undefined
            }
            leave={focusField}
          />
        </div>
      )}
      <div
        ref={composerCardRef}
        // The page ground with a resting hairline (R-32); the focus and working
        // edges turn that 1px border the accent. `composer/composerCard.ts`.
        className={composerCardClassName({ isDraggingOver })}
        // THE WORKING EDGE: an attribute, not a class, so the hook is something
        // Tailwind never had to generate. Absent when idle.
        data-working={isWorking && !waitingAsk ? 'true' : undefined}
        // Empty or written: the hook the empty-to-written motion keys off.
        data-composer-empty={hasSubmittableContent ? undefined : 'true'}
      >
        {queuedMessages.length > 0 && (
          <MessageQueue
            queuedMessages={queuedMessages}
            onRemoveMessage={handleRemoveQueuedMessage}
            onClearQueue={handleClearQueue}
            onStopAndSend={handleStopAndSend}
            // `steerApplies`, not `canSteer`: the queue decides for itself
            // whether to offer the button or the SD-8 note, and it can only
            // tell the two apart while it can still see that a turn is running.
            // `handleSteerMessage` re-checks `canSteer` before it posts, so the
            // callback being bound here grants nothing.
            onSteerMessage={steerApplies ? handleSteerMessage : undefined}
            onReorderMessages={handleReorderMessages}
            onEditMessage={handleEditMessage}
            onTriggerQueueProcessing={handleResumeQueue}
            editingMessageIdRef={editingMessageIdRef}
            isPaused={queuePausedRef.current}
          />
        )}

        {/* Why Send is off, said in the composer with the way out, instead of
            letting the person press it and meet a daemon error. */}
        {noModelConfigured && (
          <div data-testid="composer-no-model-hint" className="br-composer-notice">
            <span className="text-supporting">{NO_MODEL_COMPOSER_HINT}</span>
            <Button
              type="button"
              variant="link"
              size="xs"
              className="h-auto px-0 text-supporting"
              onClick={() => setView?.('ConfigureProviders')}
              data-testid="composer-no-model-action"
            >
              {NO_MODEL_COMPOSER_ACTION}
            </Button>
          </div>
        )}

        {/* A usage limit holds the chat: the daemon makes no model request until it is raised
            or lifted, so Send is off and the way out is one press away. */}
        {usagePausedBy && (
          <div
            data-testid="composer-usage-limit-notice"
            data-reason={usagePausedBy}
            className="br-composer-notice"
            role="status"
          >
            <span className="text-supporting">
              {usagePausedBy === 'month'
                ? usagePausedByEstimate
                  ? USAGE_LIMIT_COPY.noticeMonthNext
                  : USAGE_LIMIT_COPY.noticeMonth
                : usagePausedByEstimate
                  ? USAGE_LIMIT_COPY.noticeChatNext
                  : USAGE_LIMIT_COPY.noticeChat}
            </span>
            <Button
              type="button"
              variant="link"
              size="xs"
              className="h-auto px-0 text-supporting"
              onClick={usagePausedBy === 'month' ? openUsageSettings : usageLimit.requestOpenCard}
              data-testid="composer-usage-limit-action"
            >
              {usagePausedBy === 'month'
                ? USAGE_LIMIT_COPY.noticeMonthAction
                : USAGE_LIMIT_COPY.noticeChatAction}
            </Button>
          </div>
        )}

        {/* Images attached for a model that cannot read them. Blocks Send
            until resolved. */}
        {visionMismatch && (
          <div data-testid="composer-vision-notice" className="br-composer-notice" role="status">
            <EyeOff className="br-composer-notice__icon" aria-hidden />
            <span className="text-supporting">{COMPOSER_COPY.vision.banner}</span>
            <InfoTip label={COMPOSER_COPY.vision.banner} help={COMPOSER_COPY.vision.help} />
            <Button
              type="button"
              variant="link"
              size="xs"
              className="h-auto px-0 text-supporting"
              onClick={openModelMenu}
            >
              {COMPOSER_COPY.vision.action}
            </Button>
          </div>
        )}

        {/* Dictation's notice row: MSG-WAIT, the muted partial line, a result or
            a failure with its one action; never a toast. */}
        {dictation.available && <DictationNotices dictationKey={dictationKey} />}
        {dictation.available && dictation.notes && (
          <DictationComposerNotes
            notes={dictation.notes}
            dictationKey={dictationKey}
            onOpenSpeechSettings={() =>
              setView('settings', { section: 'dictation' } as ViewOptions)
            }
          />
        )}

        {/* What goes with the message, in one row above the text: the `/bug`
            command chip first, then references (issue #65), images and files. */}
        <ComposerChips
          command={composerCommand}
          onRemoveCommand={handleRemoveCommand}
          refs={composerRefs}
          images={pastedImages}
          files={allDroppedFiles}
          onRemoveRef={handleRemoveReference}
          onRemoveImage={handleRemovePastedImage}
          onRetryImage={(id) => void handleRetryImageSave(id)}
          onRemoveFile={handleRemoveDroppedFile}
        />

        {decisionChat && <DecisionComposer sessionId={sessionId} />}

        {keyPasteWarning && (
          <div data-testid="composer-key-paste-notice" className="br-composer-notice" role="alert">
            <span className="text-supporting">{KEY_PASTE_COPY.warning(keyPasteWarning)}</span>
            <InfoTip label={KEY_PASTE_COPY.helpName} help={KEY_PASTE_COPY.help} />
            <Button
              type="button"
              variant="link"
              size="xs"
              className="h-auto px-0 text-supporting"
              onClick={() => {
                keyPasteAllowedRef.current = displayValue.trim();
                latestEnterRef.current(keyPasteHeldSteerRef.current);
              }}
            >
              {KEY_PASTE_COPY.sendAnyway}
            </Button>
          </div>
        )}

        {/* While the draft is about a figure. Nothing is sent. */}
        <FigureChips
          sessionId={sessionId}
          draft={composerBody}
          onDraft={(body) => {
            setComposerBody(body);
            focusField();
          }}
        />

        {/* THE ONE LINE (owner, 2026-11-13): `+`, the text, the microphone and
            Send, side by side. The text grows upward with what is typed; the
            controls keep to the last line (`.br-composer-row`, composer.css). */}
        <div
          data-testid="chat-input-toolbar"
          className="br-composer-row"
          data-plus={decisionChat ? 'none' : undefined}
        >
          {/* A decision chat has nothing to attach, insert or switch on: its model
              reads the chat and answers, and calls no tools (B-3). The monitors
              stay reachable from an ordinary chat's `+`. */}
          {!decisionChat && (
            <span className="br-composer-row__slot">
              <ComposerPlusMenu
                sessionId={sessionId}
                skillCatalog={skillCatalog}
                privacyTier={sessionPrivacyTier}
                handOffKey={handOffKey}
                onAttachFiles={attachPickedFiles}
                triggerRef={plusButton}
                onQuoteFile={() => quoteFileInput.current?.click()}
                onInsertTrigger={insertTrigger}
                onOpenDecisionMonitors={onOpenDecisionMonitors}
              />
              <QuoteFileInput
                key={JSON.stringify([sessionId, sessionIncarnation, quoteScope, handOffKey])}
                inputRef={quoteFileInput}
                triggerRef={plusButton}
                composerRef={textAreaRef}
                sessionId={sessionId}
                scope={quoteScope}
              />
            </span>
          )}
          <form id={composerFormId} onSubmit={onFormSubmit} className="br-composer-row__field">
            {/* The field grows with what is typed by itself (`field-sizing:
              content` in `composer.css`, as Crew's fields do), then scrolls.
              `py-1.5` makes its box 32px around a 20px line, so a single line
              sits on the controls' centre line however the row is drawn. */}
            <textarea
              data-testid="chat-input"
              id="dynamic-textarea"
              aria-label={COMPOSER_COPY.inputLabel}
              // An invitation, never an instruction: "Ask a follow-up" once the
              // chat has messages, the open question before that. `followUp` is
              // the caller's word for a message it already shows.
              // With the `/bug` chip in the row above, the empty prose says what
              // goes after it.
              placeholder={
                crewHold?.placeholder ??
                (dictation.listening ? DICTATION_LABELS.listening : null) ??
                (composerCommand
                  ? CHIP_COMMANDS[composerCommand].placeholder
                  : decisionChat
                    ? DECISION_CHAT_PLACEHOLDER
                    : asked
                      ? COMPOSER_COPY.placeholderAnswer
                      : (followUp ?? (messagesLength ?? 0) > 0)
                        ? COMPOSER_COPY.placeholderFollowUp
                        : COMPOSER_COPY.placeholderEmpty)
              }
              // The prose after the command chip: every textarea offset is a
              // prose offset (`utils/composerCommand.ts`).
              value={composerProse}
              onChange={handleChange}
              onCompositionStart={handleCompositionStart}
              onCompositionEnd={handleCompositionEnd}
              onFocus={() => {
                if (dictationFocusArmedRef.current) dictation.noteInterest();
              }}
              onKeyDown={handleKeyDown}
              onPaste={handlePaste}
              ref={textAreaRef}
              rows={1}
              className={cn(
                'br-composer-input block w-full resize-none border-none bg-transparent px-0 py-1.5',
                COMPOSER_INPUT_TYPE_CLASS,
                'text-text-default placeholder:text-text-muted'
              )}
            />
          </form>
          {/* The microphone, immediately left of Send, which stays the row's last
              child: the footer inset and the geometry tests are derived from its
              edge (DD-60). */}
          {dictation.available && (
            <span className="br-composer-row__slot">
              <DictationButton control={dictation} setView={setView} />
            </span>
          )}
          <span className="br-composer-row__slot">{sendOrStop}</span>
        </div>

        {/* The text just sent, lifting away from where it was typed. */}
        {sendMotion.ghost && (
          <div
            key={sendMotion.ghost.id}
            aria-hidden="true"
            data-testid="composer-send-ghost"
            className={cn('br-composer-send-ghost', COMPOSER_INPUT_TYPE_CLASS)}
            style={{
              bottom: sendMotion.ghost.bottom,
              left: sendMotion.ghost.left,
              width: sendMotion.ghost.width,
              height: sendMotion.ghost.height,
            }}
            onAnimationEnd={sendMotion.clearGhost}
          >
            <div style={{ marginTop: -sendMotion.ghost.scrollTop }}>{sendMotion.ghost.text}</div>
          </div>
        )}
      </div>

      {/* THE FOOTER LINE: the folder on the left; the cost, the context ring and
          the model on the right, 12px muted, on the canvas under the card. The
          ring and the cost show only inside a chat, and a decision chat has no
          ring. */}
      <ComposerFooter
        className="br-composer-footer"
        composerRef={composerCardRef}
        model={
          <div ref={modelSlotRef} className="br-footline__model">
            <ModelEffortChip
              sessionId={sessionId}
              reasoningScope={
                sessionId
                  ? sessionReasoningScope(sessionId)
                  : draftReasoningScope(reasoningDraftKey ?? draftKey ?? anonymousReasoningDraftKey)
              }
              skillCatalog={subagentChat ? undefined : skillCatalog}
              effectiveModel={effectiveModel}
              privacyTier={sessionPrivacyTier}
              privacyBasis={privacyBasis}
              setView={setView}
              dictationDraftKey={dictationKey}
              menuClearOf={composerCardRef}
            />
          </div>
        }
        sessionId={sessionId}
        workingDir={composerWorkingDir}
        workingDirLocked={workingDirIsLocked}
        onWorkingDirChange={(newDir) => {
          setComposerWorkingDir(newDir);
          onWorkingDirChange?.(newDir);
        }}
        onRestartStart={() => setChatState?.(ChatState.RestartingAgent)}
        onRestartEnd={() => setChatState?.(ChatState.Idle)}
        showContext={!decisionChat}
        costFromLedgerOnly={decisionChat}
        totalTokens={totalTokens}
        tokenLimit={tokenLimit}
        isTokenLimitLoaded={isTokenLimitLoaded}
        boundModel={chatState === ChatState.LoadingConversation ? null : contextModel}
        tokenLimitModel={tokenLimitModel}
        onCompact={compactNow}
        toolCount={toolCount}
        inputTokens={accumulatedInputTokens}
        outputTokens={accumulatedOutputTokens}
        sessionCosts={sessionCosts}
        modelCostRows={modelCostRows}
        reloadCost={reloadCost}
        usageLimit={usageLimit}
        onOpenUsageSettings={openUsageSettings}
      />

      <ConfirmationModal
        isOpen={privateDraftAsk !== null}
        title={DICTATION_LABELS.privateDraftTitle}
        message={dictationMessage('MSG-PRIVATE-DRAFT', { model: privateDraftAsk?.model ?? '' })}
        confirmLabel={DICTATION_ACTIONS.sendAnyway}
        cancelLabel={DICTATION_ACTIONS.cancel}
        onConfirm={() => {
          const ask = privateDraftAsk;
          setPrivateDraftAsk(null);
          if (ask) runPastPrivateDraft(ask.proceed);
        }}
        onCancel={() => {
          setPrivateDraftAsk(null);
          textAreaRef.current?.focus();
        }}
      />

      <MentionPopover
        ref={mentionPopoverRef}
        isOpen={mentionPopover.isOpen && !decisionChat}
        isSlashCommand={mentionPopover.isSlashCommand}
        onClose={() => setMentionPopover((prev) => ({ ...prev, isOpen: false }))}
        onSelect={handleMentionItemSelect}
        position={mentionPopover.position}
        query={mentionPopover.query}
        selectedIndex={mentionPopover.selectedIndex}
        onSelectedIndexChange={(index) =>
          setMentionPopover((prev) => ({ ...prev, selectedIndex: index }))
        }
        workingDir={composerWorkingDir ?? undefined}
        sessionId={sessionId}
      />
    </div>
  );
}
