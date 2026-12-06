import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import ImagePreview from './ImagePreview';
import { InlineImage } from './InlineImage';
import { extractImagePaths, removeImagePathsFromText } from '../utils/imageUtils';
import { getTextContent } from '../types/message';
import { Message } from '../api';
import MessageCopyLink from './MessageCopyLink';
import { MessageActions, MessageMetaAction } from './MessageMeta';
import { ProvenanceChip } from './ProvenanceChip';
import { formatMessageTimestamp } from '../utils/timeUtils';
import { ArrowUp, ChevronDown, ChevronUp, Pencil } from './icons/app-icons';
import { Button } from './ui/button';
import { InfoTip } from './ui/info-tip';
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/Tooltip';
import { TranscriptIconButton } from './transcript/TranscriptIconButton';
import { transcriptCopy } from './transcript/copy';
import { CommandChip, ResourceRefChip, ResourceRefText } from './ResourceRefChip';
import { composerCardSurfaceClassName } from './composer/composerCard';
import { joinComposerText, removeComposerRefAt, splitComposerText } from '../utils/composerRefs';
import {
  composerTextOfSent,
  joinLeadingCommand,
  splitLeadingCommand,
} from '../utils/composerCommand';
import { CLAMP_EXPAND_MS, CLAMP_MAX_HEIGHT_PX, describeMessageLength } from '../utils/messageClamp';
import { cn } from '../utils';
import { DictationButton, DictationNotices } from './dictation/DictationButton';
import { isDictationInserting, noteDictationEdit } from './dictation/dictationSession';
import { dictationContext, useDictationComposer } from './dictation/useDictationComposer';
import { recordComposerDictation } from '../utils/composerDrafts';
import {
  mapComposerDictation,
  postCorrectionObservations,
  type DictatedSpan,
} from '../utils/dictationLedger';
import type { View, ViewOptions } from '../utils/navigationUtils';
import { apiKeyShapeIn, KEY_PASTE_COPY } from '../utils/apiKeyShape';

/**
 * The long-message clamp has three states, not two, because the expansion has
 * to animate from a height we know to a height we do not:
 *
 *   collapsed  capped at CLAMP_MAX_HEIGHT_PX, clipped, the fade drawn
 *   expanding  cap pinned to the measured content height, so the growth
 *              animates over --dur-med; still clipped, so the growth is visible
 *   open       no cap at all — a 5000-line paste cannot be bounded by any
 *              literal, so the cap is REMOVED rather than raised. The design
 *              specimen's `max-height: 1200px` would silently clip anything
 *              taller than 1200px, which is precisely the message this feature
 *              exists for.
 *
 * Collapsing skips `expanding` entirely: the design specifies collapse as
 * instant, "because you are moving away from it".
 */
type ClampState = 'collapsed' | 'expanding' | 'open';

/**
 * The edit box's starting text for a sent message: `composerTextOfSent`, so a
 * `/bug` chip sent with no prose draws the same chip the transcript does.
 * Saving it unchanged is still a no-op: the comparison is on trimmed text.
 */
const editableText = (text: string): string => composerTextOfSent(text);

/**
 * **More in Settings** from the editor's setup popover when no `setView` was
 * given: the app uses a hash router, so this lands on the same Speech models
 * section `setView('settings', { section: 'dictation' })` does.
 */
const openSettingsByRoute = (): void => {
  window.location.hash = '#/settings?section=dictation';
};

interface UserMessageProps {
  message: Message;
  /**
   * Save an edit. Returning `false` refuses it before anything changed — a chat held for its Crew
   * access (F1) — and the editor stays open with the person's words in it.
   */
  onMessageUpdate?: (
    messageId: string,
    newContent: string,
    editType?: 'diverge' | 'edit'
  ) => unknown;
  /**
   * D4: send this message's text as a new message. Offered only for a steer
   * the daemon stored as unanswered, and only while no turn is running —
   * absent otherwise, which hides the control.
   */
  onSendAgain?: (text: string) => void;
  deliveryUnconfirmed?: boolean;
  /**
   * The chat this message belongs to, which the editor's microphone names as its
   * target (`editor` with `session_id`, DD-30). Without it the editor dictates
   * with public terms only.
   */
  sessionId?: string;
  sessionIncarnation?: string;
  /** Where the microphone's **More in Settings** goes; without it the link opens Settings by route. */
  setView?: (view: View, options?: ViewOptions) => void;
}

export default function UserMessage({
  message,
  onMessageUpdate,
  onSendAgain,
  deliveryUnconfirmed = false,
  sessionId,
  sessionIncarnation,
  setView,
}: UserMessageProps) {
  const contentRef = useRef<HTMLDivElement | null>(null);
  const bubbleRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const editComposing = useRef(false);
  const editCompositionEpoch = useRef(0);
  const [deferEditCommand, setDeferEditCommand] = useState(false);
  const commandCaret = useRef<{
    field: HTMLTextAreaElement;
    caret: number;
    prose: string;
    epoch: number;
  } | null>(null);
  const editButtonRef = useRef<HTMLButtonElement>(null);
  // Set when the editor closes by the person's own act (Cancel, Escape, Save),
  // so focus goes back to the Edit button that opened it instead of to the body.
  const restoreEditFocus = useRef(false);
  const [isEditing, setIsEditing] = useState(false);
  const [editContent, setEditContent] = useState('');
  const editSpansRef = useRef<DictatedSpan[]>([]);
  const ledgerTextRef = useRef('');
  const fieldEditRef = useRef<{ text: string; caret: number } | null>(null);
  const editGenerationRef = useRef(0);
  const savingRef = useRef(false);
  useLayoutEffect(() => {
    const edit = fieldEditRef.current;
    editSpansRef.current = mapComposerDictation(
      editSpansRef.current,
      ledgerTextRef.current,
      editContent,
      edit?.text === editContent,
      edit?.caret
    );
    ledgerTextRef.current = editContent;
    fieldEditRef.current = null;
  }, [editContent]);
  const [hasBeenEdited, setHasBeenEdited] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Sticky per message, and component-local on purpose. The transcript keys
  // every message by `message.id` (`ProgressiveMessageList`), so this survives
  // every re-render the list does — including one per streamed token of the
  // reply below it, which is exactly the "never re-collapses while you are
  // reading" the design asks for. It does NOT survive leaving the session and
  // coming back, and should not: a module-level registry of expanded ids would
  // be an unbounded cache that also decides, on your behalf, that a chat you
  // reopened tomorrow should start unfolded.
  const [clampState, setClampState] = useState<ClampState>('collapsed');
  const [expandedHeight, setExpandedHeight] = useState<number | null>(null);
  const clampBodyId = useId();

  // Extract text content from the message
  const textContent = getTextContent(message);

  // Extract image paths from the message
  const imagePaths = extractImagePaths(textContent);

  // Extract structured ImageContent blocks (new sessions only; pre-v-next sessions have no image blocks)
  const imageContentBlocks = useMemo(
    () => message.content.filter((c) => c.type === 'image'),
    [message.content]
  );

  // Remove image paths and injected context blocks from display text
  const displayText = useMemo(
    () =>
      removeImagePathsFromText(textContent, imagePaths)
        .replace(/<info-msg>[\s\S]*?<\/info-msg>(\s*\\?")?/gi, '')
        .trim(),
    [textContent, imagePaths]
  );

  // Issue #65 — the edit box is a second composer, so it follows the same rule:
  // prose in the textarea, references as chips. Without this, "Edit" would be
  // the one place the `<biorouter-ref …>` markup still leaks, and a user tidying
  // their sentence would delete half a tag and silently lose the reference.
  const editRefs = useMemo(() => splitComposerText(editContent).refs, [editContent]);
  const editBody = useMemo(() => splitComposerText(editContent).body, [editContent]);
  // …and a leading `/bug ` is the command chip, as in the composer. The message
  // keeps it at its start; the textarea holds the prose after it.
  const { command: editCommand, prose: editProse } = useMemo(
    () => (deferEditCommand ? { command: null, prose: editBody } : splitLeadingCommand(editBody)),
    [deferEditCommand, editBody]
  );

  // The editor's microphone (DD-60), immediately left of Save, so Save stays
  // last. Editing a message is writing in a composer; its text goes in at the
  // caret as one undo step, and nothing is saved by itself (DD-70).
  const editRefsRef = useRef(editRefs);
  editRefsRef.current = editRefs;
  const editCommandRef = useRef(editCommand);
  editCommandRef.current = editCommand;
  const editProseRef = useRef(editProse);
  editProseRef.current = editProse;
  const dictationKey = `editor:${message.id}`;
  const dictation = useDictationComposer({
    key: dictationKey,
    textAreaRef: textareaRef,
    storesDraft: false,
    isComposing: () => editComposing.current,
    target: () => {
      const field = textareaRef.current;
      const prose = editProseRef.current;
      const at = Math.min(field?.selectionStart ?? prose.length, prose.length);
      // At most 2 KiB of UTF-8, cut on a character boundary, as the chat composer's:
      // `POST /dictation/streams` answers 413 above it.
      const context = dictationContext(prose.slice(0, at));
      return {
        target_kind: 'editor',
        ...(sessionId && sessionIncarnation
          ? { session_id: sessionId, session_incarnation: sessionIncarnation }
          : {}),
        ...(context ? { context } : {}),
      };
    },
    setByState: (value, caret) => {
      const field = textareaRef.current;
      const epoch = editCompositionEpoch.current;
      setEditContent(
        joinComposerText(joinLeadingCommand(editCommandRef.current, value), editRefsRef.current)
      );
      setError(null);
      requestAnimationFrame(() => {
        if (
          field &&
          field === textareaRef.current &&
          document.activeElement === field &&
          epoch === editCompositionEpoch.current &&
          !editComposing.current
        ) {
          field.setSelectionRange(caret, caret);
        }
      });
    },
    onInserted: (event) => {
      const prefix = joinLeadingCommand(editCommandRef.current, '').length;
      const before = joinComposerText(
        joinLeadingCommand(editCommandRef.current, event.before),
        editRefsRef.current
      );
      const recorded = recordComposerDictation(
        editSpansRef.current,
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
      editSpansRef.current = recorded.dictation;
      ledgerTextRef.current = recorded.text;
    },
    // The editor's field exists only while editing: a closed editor neither attaches to the
    // session nor offers itself to fn, so a dictation never chooses a field that is not there
    // (a transcript then would have gone nowhere).
    enabled: isEditing,
  });
  const lastEditProseRef = useRef(editProse);
  useLayoutEffect(() => {
    const before = lastEditProseRef.current;
    lastEditProseRef.current = editProse;
    if (before === editProse || isDictationInserting(dictationKey)) return;
    const field = textareaRef.current;
    const caret = field && document.activeElement === field ? field.selectionEnd : undefined;
    noteDictationEdit(dictationKey, before, editProse, caret);
  }, [editProse, dictationKey]);
  const dictating = dictation.available && dictation.holdsComposer;

  // Memoize the timestamp
  const timestamp = useMemo(() => formatMessageTimestamp(message.created), [message.created]);

  // `?? undefined` is load-bearing: the generated field is `MessageProvenance | null`
  // and the chip's prop is optional (`?:`), which TypeScript does not unify.
  const provenance = message.metadata?.provenance ?? undefined;

  // Length alone decides the clamp; the content's shape decides only whether the
  // count is stated in lines and bytes or in words. All of it is pure — see
  // `utils/messageClamp.ts`.
  const { shouldClamp, label: lengthLabel } = useMemo(
    () => describeMessageLength(displayText),
    [displayText]
  );
  const isOpen = clampState !== 'collapsed';
  // `expanding` still clips: the cap is animating, so the fade has to stay until
  // it lands or the bottom line pops into view before the bubble reaches it.
  const isClamped = shouldClamp && clampState !== 'open';

  const toggleClamp = useCallback(() => {
    if (clampState !== 'collapsed') {
      setClampState('collapsed');
      return;
    }
    // Measured here, from the live DOM, rather than in an effect: `scrollHeight`
    // reports the full unclipped height *while* the element is still clipped,
    // which is both the number the animation needs and a number that stops
    // existing the moment the cap comes off.
    const measured = bubbleRef.current?.scrollHeight ?? 0;
    if (measured > 0) {
      setExpandedHeight(measured);
      setClampState('expanding');
    } else {
      // No layout to measure (a hidden pane, or a test renderer that does not
      // lay out). Open directly rather than pinning the bubble to a height of
      // zero, which would hide the message the user just asked to see.
      setClampState('open');
    }
  }, [clampState]);

  useEffect(() => {
    if (clampState !== 'expanding') return;
    // A timer rather than `transitionend`, because `transitionend` is not
    // guaranteed to arrive: the global `prefers-reduced-motion` reset in
    // `main.css` cuts every transition to 0.01ms, and a hidden pane never runs
    // one at all. A message left pinned at a stale pixel height would clip, so
    // the release must not depend on an event. The swap itself is a visual
    // no-op — the element is already at the height it is being released to.
    const timer = window.setTimeout(() => setClampState('open'), CLAMP_EXPAND_MS);
    return () => window.clearTimeout(timer);
  }, [clampState]);

  // The editor replaced the bubble, and with it the button the person pressed:
  // when it closes, hand focus back to that button's successor.
  useEffect(() => {
    if (isEditing || !restoreEditFocus.current) return;
    restoreEditFocus.current = false;
    editButtonRef.current?.focus();
  }, [isEditing]);

  // Effect to handle message content changes and ensure persistence
  useEffect(() => {
    // If we're not editing, update the edit content to match the current message
    if (!isEditing) {
      setEditContent(editableText(displayText));
    }
  }, [message.content, displayText, message.id, isEditing]);

  // Initialize edit mode with current message content
  const initializeEditMode = useCallback(() => {
    editComposing.current = false;
    setDeferEditCommand(false);
    editSpansRef.current = [];
    editGenerationRef.current += 1;
    ledgerTextRef.current = editableText(displayText);
    setEditContent(editableText(displayText));
    setError(null);
  }, [displayText]);

  // Handle edit button click
  const handleEditClick = useCallback(() => {
    const newEditingState = !isEditing;
    setIsEditing(newEditingState);

    // Initialize edit content when entering edit mode
    if (newEditingState) {
      initializeEditMode();
      const generation = editGenerationRef.current;
      const epoch = editCompositionEpoch.current;
      window.electron.logInfo(`Edit interface shown for message: ${message.id}`);

      // Focus the textarea after a brief delay to ensure it's rendered
      setTimeout(() => {
        if (
          textareaRef.current &&
          generation === editGenerationRef.current &&
          epoch === editCompositionEpoch.current &&
          !editComposing.current
        ) {
          textareaRef.current.focus();
          textareaRef.current.setSelectionRange(
            textareaRef.current.value.length,
            textareaRef.current.value.length
          );
        }
      }, 50);
    }

    window.electron.logInfo(`Edit state toggled: ${newEditingState} for message: ${message.id}`);
  }, [isEditing, initializeEditMode, message.id]);

  const rememberCommandCaret = useCallback((field: HTMLTextAreaElement) => {
    const converted = splitLeadingCommand(field.value);
    if (!converted.command) return;
    const caret = Math.max(0, field.selectionStart - (field.value.length - converted.prose.length));
    commandCaret.current = {
      field,
      caret,
      prose: converted.prose,
      epoch: editCompositionEpoch.current,
    };
  }, []);

  useLayoutEffect(() => {
    const pending = commandCaret.current;
    if (!pending || !editCommand) return;
    commandCaret.current = null;
    if (
      pending.field === textareaRef.current &&
      document.activeElement === pending.field &&
      pending.prose === editProse &&
      pending.epoch === editCompositionEpoch.current &&
      !editComposing.current
    )
      pending.field.setSelectionRange(pending.caret, pending.caret);
  }, [editCommand, editProse]);

  function finishEditComposition(field: HTMLTextAreaElement) {
    editComposing.current = false;
    if (!deferEditCommand) return;
    const epoch = editCompositionEpoch.current;
    // The final input can follow compositionend. Keep its raw text until that event has run.
    window.setTimeout(() => {
      if (
        field !== textareaRef.current ||
        editComposing.current ||
        epoch !== editCompositionEpoch.current
      )
        return;
      rememberCommandCaret(field);
      setDeferEditCommand(false);
    }, 0);
  }

  const handleContentChange = useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => {
      // The textarea holds the prose; the command and the references ride along
      // untouched. `/bug ` typed at the start with no chip yet becomes the chip
      // (the split claims it); the caret goes back to where the user was typing.
      const value = e.target.value;
      if (!editCommand && !deferEditCommand && !editComposing.current)
        rememberCommandCaret(e.target);
      const newContent = joinComposerText(joinLeadingCommand(editCommand, value), editRefs);
      if (!isDictationInserting(dictationKey)) {
        fieldEditRef.current = {
          text: newContent,
          caret: e.target.selectionEnd + joinLeadingCommand(editCommand, '').length,
        };
      }
      setEditContent(newContent);
      setError(null); // Clear any previous errors
    },
    [editCommand, deferEditCommand, editRefs, dictationKey, rememberCommandCaret]
  );

  const handleRemoveEditReference = useCallback((index: number) => {
    setEditContent((current) => removeComposerRefAt(current, index));
  }, []);

  // Removing the chip keeps the prose: the message is no longer a command.
  const handleRemoveEditCommand = useCallback(() => {
    setEditContent((current) => {
      const { body, refs } = splitComposerText(current);
      return joinComposerText(splitLeadingCommand(body).prose, refs);
    });
    textareaRef.current?.focus();
  }, []);

  // Models PR 4, decision 8: an edit holding a provider key shape waits for the person's
  // Send anyway, as the composer's message does. The allowed text is remembered, so a changed
  // edit asks again.
  const [keyPasteWarning, setKeyPasteWarning] = useState<{
    provider: string;
    editType: 'diverge' | 'edit';
  } | null>(null);
  const keyPasteAllowedRef = useRef<string | null>(null);
  useEffect(() => {
    setKeyPasteWarning(null);
  }, [editContent]);

  const handleSave = useCallback(
    (editType: 'diverge' | 'edit') => {
      if (editContent.trim().length === 0) {
        setError(transcriptCopy.edit.empty);
        return;
      }

      if (editContent.trim() === displayText.trim()) {
        restoreEditFocus.current = true;
        setIsEditing(false);
        return;
      }

      const keyShape = apiKeyShapeIn(editContent);
      if (keyShape && keyPasteAllowedRef.current !== editContent) {
        setKeyPasteWarning({ provider: keyShape, editType });
        return;
      }
      keyPasteAllowedRef.current = null;
      setKeyPasteWarning(null);

      if (!onMessageUpdate || !message.id || savingRef.current) return;
      const generation = editGenerationRef.current;
      const spans = editType === 'edit' ? editSpansRef.current : [];
      savingRef.current = true;
      let submitted: unknown;
      try {
        submitted = onMessageUpdate(message.id, editContent, editType);
      } catch {
        savingRef.current = false;
        return;
      }
      const complete = (accepted: unknown) => {
        savingRef.current = false;
        if (generation !== editGenerationRef.current || accepted === false) return;
        editSpansRef.current = [];
        if (accepted === true) postCorrectionObservations(spans, sessionId);
        setHasBeenEdited(true);
        restoreEditFocus.current = true;
        setIsEditing(false);
      };
      if (submitted && typeof (submitted as PromiseLike<unknown>).then === 'function') {
        void Promise.resolve(submitted).then(complete, () => {
          savingRef.current = false;
        });
      } else complete(submitted);
    },
    [editContent, displayText, onMessageUpdate, message.id, sessionId]
  );

  // Handle cancel action
  const handleCancel = useCallback(() => {
    editGenerationRef.current += 1;
    editSpansRef.current = [];
    ledgerTextRef.current = editableText(displayText);
    fieldEditRef.current = null;
    restoreEditFocus.current = true;
    setIsEditing(false);
    setEditContent(editableText(displayText)); // Reset to original content
    setError(null);
  }, [displayText]);

  // Handle keyboard events for accessibility
  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLElement>) => {
      if (e.nativeEvent.isComposing || editComposing.current) return;
      window.electron.logInfo(
        `Key pressed: ${e.key}, metaKey: ${e.metaKey}, ctrlKey: ${e.ctrlKey}`
      );

      // Dictation first: the chord, Enter (stops, never saves) and Escape (cancels
      // the dictation, not the edit) while it holds the editor.
      if (dictation.handleKeyDown(e)) return;

      if (e.key === 'Escape') {
        e.preventDefault();
        handleCancel();
      } else if (
        e.key === 'Backspace' &&
        editCommand &&
        e.currentTarget instanceof HTMLTextAreaElement &&
        e.currentTarget.selectionStart === 0 &&
        e.currentTarget.selectionEnd === 0
      ) {
        // As in the composer: Backspace at the start of the prose takes the chip.
        e.preventDefault();
        handleRemoveEditCommand();
      } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        // ⌘↵ is the card's primary action, Save, the same as its filled button.
        e.preventDefault();
        window.electron.logInfo('Cmd+Enter detected, calling handleSave');
        handleSave('edit');
      }
    },
    [dictation, editCommand, handleCancel, handleRemoveEditCommand, handleSave]
  );

  // Auto-resize textarea based on content
  useEffect(() => {
    if (textareaRef.current && isEditing) {
      textareaRef.current.style.height = 'auto';
      textareaRef.current.style.height = `${Math.min(textareaRef.current.scrollHeight, 200)}px`;
    }
  }, [editContent, isEditing]);

  const steerState = deliveryUnconfirmed
    ? {
        word: transcriptCopy.steer.notDelivered,
        help: transcriptCopy.steer.notDeliveredHelp,
      }
    : message.metadata?.steerOutcome === 'unanswered'
      ? {
          word: transcriptCopy.steer.notAnswered,
          help: transcriptCopy.steer.notAnsweredHelp,
        }
      : null;

  // The message's floating actions. They float over the bubble's top right,
  // or, when a provenance chip sits there, on the chip's line to its left
  // (`message-meta.css`), so they never cover the chip.
  const actions = (
    <MessageActions
      align="end"
      timestamp={hasBeenEdited ? transcriptCopy.message.edited(timestamp) : timestamp}
    >
      {/* Only where an edit can be saved (E-12): a read-only transcript (a
          subagent's tab in a browser, a message whose delivery is still being
          confirmed) passes no `onMessageUpdate`, and a pencil there opened an
          editor whose Save did nothing. Copy stays everywhere. */}
      {onMessageUpdate && (
        <TranscriptIconButton
          ref={editButtonRef}
          onClick={handleEditClick}
          label={transcriptCopy.message.editNamed(displayText)}
          tip={transcriptCopy.message.edit}
          aria-expanded={isEditing}
          icon={<Pencil aria-hidden="true" />}
        />
      )}
      {/* Copy takes the whole thing, collapsed or not: the clamp is a view
          state, never a content state. Both payloads are already safe: the
          plain-text one is `displayText` itself, and the HTML one is cloned
          from `contentRef`, the text div INSIDE the clipped bubble, which holds
          every line whatever the cap above it says. */}
      <MessageCopyLink text={displayText} contentRef={contentRef} />
    </MessageActions>
  );

  return (
    // The whole row is the actions' scope: hovering or focusing anything in it
    // shows the floating cluster over the bubble's top right. The row's own
    // entrance and its gap to the message above belong to the list
    // (`ProgressiveMessageList`), which knows whether it arrived live.
    <div className="br-message-actions-scope w-full">
      <div className="flex flex-col">
        {/* BR-71 §5: a message injected from another session is labeled in the
            transcript for as long as it exists — including while it is being
            edited, which is why this sits above the isEditing branch. Ordinary
            same-session messages have no provenance and the chip renders null,
            so the wrapper is only mounted when there is something to say. */}
        {provenance && (
          <div className="flex justify-end mb-1">
            <div className="br-message-actions-chip flex min-w-0 max-w-full items-center gap-2">
              {!isEditing && actions}
              <ProvenanceChip provenance={provenance} />
            </div>
          </div>
        )}
        {isEditing ? (
          // Editing a message is writing in a composer, so this is the
          // composer's card (ruling 21): its surface is the one class list
          // ChatInput's card reads (`composer/composerCard.ts`), the page ground
          // with the resting hairline whose 1px edge turns the accent while the
          // textarea has focus (R-32), and no fill. The buttons inside rest as
          // they do on any page ground. Inside the 760 column: no second box
          // around the textarea, and no line explaining the buttons, whose
          // tooltips do.
          <div
            data-testid="message-edit-card"
            className={cn(
              'w-full rounded-container px-4 pt-3 pb-2 text-text-default',
              composerCardSurfaceClassName
            )}
          >
            {(editCommand || editRefs.length > 0) && (
              <div
                data-testid="edit-reference-rail"
                className="mb-2 flex flex-wrap items-center gap-1.5"
              >
                {editCommand && (
                  <CommandChip command={editCommand} onRemove={handleRemoveEditCommand} />
                )}
                {editRefs.map((ref, index) => (
                  <ResourceRefChip
                    key={`${ref.kind}:${ref.value}`}
                    refSpan={ref}
                    onRemove={() => handleRemoveEditReference(index)}
                  />
                ))}
              </div>
            )}
            <textarea
              ref={textareaRef}
              value={editProse}
              onChange={handleContentChange}
              onCompositionStart={() => {
                editComposing.current = true;
                editCompositionEpoch.current += 1;
                if (!editCommand) setDeferEditCommand(true);
              }}
              onCompositionEnd={(event) => finishEditComposition(event.currentTarget)}
              onKeyDown={handleKeyDown}
              onFocus={dictation.noteInterest}
              rows={3}
              className="block w-full resize-none border-0 bg-transparent p-0 text-body text-text-default outline-none placeholder:text-text-muted"
              style={{
                maxHeight: '300px',
                fontFamily: 'inherit',
                wordBreak: 'break-word',
                overflowWrap: 'break-word',
              }}
              placeholder={transcriptCopy.edit.placeholder}
              aria-label={transcriptCopy.edit.textbox}
              aria-describedby={error ? `error-${message.id}` : undefined}
            />
            {dictation.available && <DictationNotices dictationKey={dictationKey} />}
            {error && (
              <div
                id={`error-${message.id}`}
                className="text-text-danger text-supporting mt-2"
                role="alert"
                aria-live="polite"
              >
                {error}
              </div>
            )}
            {keyPasteWarning && (
              <div
                data-testid="edit-key-paste-notice"
                className="text-supporting mt-2 flex flex-wrap items-baseline gap-x-2"
                role="alert"
              >
                <span>{KEY_PASTE_COPY.warning(keyPasteWarning.provider)}</span>
                <InfoTip label={KEY_PASTE_COPY.helpName} help={KEY_PASTE_COPY.help} />
                <Button
                  type="button"
                  variant="link"
                  size="xs"
                  className="h-auto px-0 text-supporting"
                  onClick={() => {
                    keyPasteAllowedRef.current = editContent;
                    handleSave(keyPasteWarning.editType);
                  }}
                >
                  {KEY_PASTE_COPY.sendAnyway}
                </Button>
              </div>
            )}
            <div className="mt-2 flex items-center justify-end gap-2">
              <Button
                onClick={handleCancel}
                variant="ghost"
                size="sm"
                aria-label={transcriptCopy.edit.cancelLabel}
              >
                {transcriptCopy.edit.cancel}
              </Button>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    onClick={() => handleSave('diverge')}
                    variant="secondary"
                    size="sm"
                    disabled={dictating}
                  >
                    {transcriptCopy.edit.saveAsNew}
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{transcriptCopy.edit.saveAsNewHelp}</TooltipContent>
              </Tooltip>
              {dictation.available && (
                <DictationButton control={dictation} setView={setView ?? openSettingsByRoute} />
              )}
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button onClick={() => handleSave('edit')} size="sm" disabled={dictating}>
                    {transcriptCopy.edit.save}
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{transcriptCopy.edit.saveHelp}</TooltipContent>
              </Tooltip>
            </div>
          </div>
        ) : (
          // Normal message display
          <div className="message flex justify-end w-full">
            {/* The bubble's column anchors the floating cluster, so the
                cluster's right edge is the bubble's (the layout e2e measures
                exactly that, against `data-message-meta`). */}
            <div className="br-message-actions-anchor flex flex-col max-w-[85%] w-fit min-w-0">
              {!provenance && actions}
              <div className="flex flex-col min-w-0">
                {/* The user's turn is tinted only so the eye can find the boundary
                    when scrolling. It is NOT an accent surface — a solid coral block
                    shouts on a canvas whose whole thesis is calm (design.md §4.18).
                    The fill IS the boundary, so the border it also carried was the
                    edge stated twice; it goes, and the radius joins the ladder at
                    `--radius-container` (12px) rather than sitting on Tailwind's
                    stock `rounded-xl`. Padding is the specified 10×14. */}
                {/* The clamp lives on THIS div and not on the text child below,
                    because this is the div that carries the fill. The cut is
                    faded with the bubble's OWN fill token, so it reads as "there
                    is more" rather than as a rendering bug and needs no second
                    colour chosen per theme family — and a gradient drawn on the
                    text child would be fading to a colour that is not behind it.
                    The clipping has to sit on the same element for the same
                    reason: clip the text and the tint keeps its full height,
                    leaving an empty coloured tail under the fade. */}
                <div
                  ref={bubbleRef}
                  id={clampBodyId}
                  data-testid="user-message-bubble"
                  style={
                    isClamped
                      ? {
                          maxHeight:
                            clampState === 'collapsed'
                              ? `${CLAMP_MAX_HEIGHT_PX}px`
                              : expandedHeight !== null
                                ? `${expandedHeight}px`
                                : undefined,
                        }
                      : undefined
                  }
                  className={cn(
                    'flex w-fit max-w-full min-w-0 self-end rounded-container bg-background-medium px-3.5 py-2.5',
                    isClamped && [
                      'relative overflow-hidden',
                      "after:pointer-events-none after:absolute after:inset-x-0 after:bottom-0 after:h-14 after:content-['']",
                      'after:bg-[linear-gradient(to_bottom,transparent,var(--background-medium))]',
                    ],
                    // Only the growth animates. Collapsing re-renders without
                    // this class in the same frame as the smaller cap, so it is
                    // instant, which is what the design asks for.
                    clampState === 'expanding' &&
                      'transition-[max-height] duration-[var(--dur-med)] ease-[var(--ease-out)]'
                  )}
                >
                  {/* min-w-0 is required on this flex item: overflow-wrap:break-word
                      (break-words) prevents *visual* overflow but does NOT reduce the
                      element's intrinsic min-content width, so a long unbroken token
                      (e.g. a comma-separated number list with no spaces) keeps the
                      flex item at full-token width and bleeds past the bubble. min-w-0
                      lets the item shrink so the break can happen. */}
                  {/* A sent message keeps its `<biorouter-ref …>` tags — they
                      are what the agent read, what a reload replays and what an
                      edit re-sends — so the transcript draws them as chips
                      rather than letting the user watch their own message come
                      back as XML. Anything the parser refuses stays visible as
                      the text it is, which is honest: the backend ignored it
                      too. */}
                  <div
                    ref={contentRef}
                    className="min-w-0 text-body text-text-default whitespace-pre-wrap break-words"
                  >
                    <ResourceRefText text={displayText} />
                  </div>
                </div>

                {/* The control sits BELOW the bubble, not inside it: it belongs
                    to the message, not to the text. It carries the count,
                    because the count is the whole point — it is what tells you
                    whether expanding is worth it, and a bare "Show more" does
                    not. Geometry from the design specimen's `.pastefoot`: 6px
                    above, 10px between the two, hugging the same edge the bubble
                    hugs. It is a separate row from `MessageMeta` on purpose —
                    "how big is this" and "when was it sent" are different
                    questions, and running them together reads as one string of
                    metadata. */}
                {shouldClamp && (
                  <div className="mt-1.5 flex h-5 items-center justify-end gap-2.5">
                    <MessageMetaAction
                      onClick={toggleClamp}
                      icon={isOpen ? <ChevronUp /> : <ChevronDown />}
                      aria-expanded={isOpen}
                      aria-controls={clampBodyId}
                    >
                      {isOpen ? transcriptCopy.message.showLess : transcriptCopy.message.showMore}
                    </MessageMetaAction>
                    <span
                      data-testid="message-clamp-count"
                      className="text-supporting text-text-muted tabular-nums"
                    >
                      {lengthLabel}
                    </span>
                  </div>
                )}

                {/* Render images if any */}
                {imagePaths.length > 0 && (
                  <div className="flex flex-wrap gap-2 mt-2">
                    {imagePaths.map((imagePath, index) => (
                      <ImagePreview key={index} src={imagePath} alt={`Pasted image ${index + 1}`} />
                    ))}
                  </div>
                )}

                {/* Render structured ImageContent blocks (new sessions) */}
                {imageContentBlocks.length > 0 && (
                  <div className="flex flex-wrap gap-2 mt-2">
                    {imageContentBlocks.map((block, idx) =>
                      block.type === 'image' ? (
                        <InlineImage
                          key={idx}
                          kind="data"
                          data={block.data}
                          mimeType={block.mimeType}
                        />
                      ) : null
                    )}
                  </div>
                )}

                {/* D4: a steer the turn accepted and then ended without reading.
                    Stored so the words are never lost, and drawn as what it is
                    — it used to look exactly like a delivered message, sitting
                    unanswered in the middle of the conversation. */}
                {steerState && (
                  <div
                    data-testid="steer-unanswered"
                    className="mt-1.5 flex items-center justify-end gap-2.5 text-supporting text-text-muted"
                  >
                    <span className="inline-flex items-center gap-1">
                      {steerState.word}
                      <InfoTip label={steerState.word} help={steerState.help} />
                    </span>
                    {onSendAgain && (
                      <MessageMetaAction
                        onClick={() => onSendAgain(displayText)}
                        icon={<ArrowUp />}
                        aria-label={transcriptCopy.message.sendAgainLabel}
                      >
                        {transcriptCopy.message.sendAgain}
                      </MessageMetaAction>
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
