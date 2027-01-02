/**
 * Hub Component
 *
 * The Hub is the main landing page and entry point for the Biorouter Desktop application.
 * It serves as the welcome screen where users can start new conversations.
 *
 * Key Responsibilities:
 * - Displays SessionInsights (greeting + usage heatmap)
 * - Provides a ChatInput for users to start new conversations
 * - Creates a new session and navigates to Pair with the session ID
 * - Shows a spinner in Send while the session is being created
 * - Holds a side panel (panel.md 2.2): what is opened in it before the first message goes to the
 *   chat that message starts
 *
 * Navigation Flow:
 * Hub (input submission) → Create Session → Pair (with session ID and initial message)
 */

import { useId, useState } from 'react';
import { SessionInsights } from './sessions/SessionsInsights';
import ChatInput, { takeDirectComposerSubmit } from './ChatInput';
import { holdInitialComposerSubmit } from '../utils/initialComposerSubmit';
import { ChatState } from '../types/chatState';
import 'react-toastify/dist/ReactToastify.css';
import { View, ViewOptions } from '../utils/navigationUtils';
import { useConfig } from './ConfigContext';
import {
  getExtensionConfigsWithOverrides,
  clearExtensionOverrides,
} from '../store/extensionOverrides';
import { getInitialWorkingDir } from '../utils/workingDir';
import { createSession } from '../sessions';
import { isPublicChatDeclined } from '../utils/sessionDecisions';
import {
  adoptDraftReasoningEffort,
  draftReasoningScope,
  getReasoningEffort,
} from '../store/reasoningEffort';
import { PrivacyTiersOffNote } from './privacy/PrivacyTiersOffNote';
import type { UserAttachment } from '../types/message';
import { toastError } from '../toasts';
import { startChatFailureNotice } from '../utils/startChatFailure';
import { useConfirmNewChatModel } from './privacy/useConfirmNewChatModel';
import { HOME_COMPOSER_DRAFT_KEY } from '../utils/composerDrafts';
import { adoptMultiplexDraft, getMultiplexDraft } from './bottom_menu/multiplexSwitch';
import { useModelAndProvider } from './ModelAndProviderContext';
import { DraftMonitorsDialog } from './decisions/DraftMonitorsDialog';
import {
  chatModelKey,
  draftStartFields,
  useDraftDecisionSettings,
} from './decisions/draftDecisionSettings';
import { usePublicDecisionConfirm } from './decisions/usePublicDecisionConfirm';
import { useIsMobile } from '../hooks/use-mobile';
import { cn } from '../utils';
import ArtifactViewer from './artifacts/ArtifactViewer';
import {
  ArtifactChatProvider,
  createArtifactIndexStore,
  type ArtifactChatContextValue,
} from './artifacts/ArtifactChatContext';
import { useArtifactPanel } from './artifacts/useArtifactPanel';
import { PanelHeaderButton } from './artifacts/panel/PanelHeaderButton';
import { panelStore } from './artifacts/panel/panelStore';
import { usePanelCommands } from './artifacts/panel/panelToggleRegistry';
import type { PanelKey } from './artifacts/panel/panelTypes';
import { usePanel } from './artifacts/panel/usePanel';
import { usePanelSelection } from './artifacts/panel/usePanelSelection';

/** Home's own panel, until the chat its first message starts takes it. */
const HOME_PANEL: PanelKey = 'tab:home';

/** Home has no chat, so nothing made in one. */
const NO_CHAT: ArtifactChatContextValue = { index: createArtifactIndexStore() };

export default function Hub({
  setView,
}: {
  setView: (view: View, viewOptions?: ViewOptions) => void;
}) {
  const { extensionsList } = useConfig();
  const [workingDir, setWorkingDir] = useState(getInitialWorkingDir());
  const [isCreatingSession, setIsCreatingSession] = useState(false);
  const confirmNewChatModel = useConfirmNewChatModel();
  // DR-33 (design §4): monitors set before the first message, held under Home's
  // draft key and sent with the start, against the model new chats start on.
  const { currentProvider, currentModel } = useModelAndProvider();
  const [monitorsOpen, setMonitorsOpen] = useState(false);
  const [draftDecisions, setDraftDecisions] = useDraftDecisionSettings(HOME_COMPOSER_DRAFT_KEY);
  const publicDecisionConfirm = usePublicDecisionConfirm('send');

  const isMobile = useIsMobile();
  const panelOpen = usePanel(HOME_PANEL).open;
  const panelId = useId();
  const panel = useArtifactPanel({ panelKey: HOME_PANEL, isMobile, allowWindowResize: true });
  usePanelCommands({ key: HOME_PANEL, enabled: true, toggle: panel.togglePanel });
  // Not while a fresh sheet still measures: it takes no room yet, so nothing moves for it.
  const panelAbove =
    panel.splitPaneProps['data-preview-layout'] === 'stack' &&
    panel.splitPaneProps['data-preview-measuring'] === undefined;
  // What is selected in the panel here goes with the first message, which the chat sends.
  usePanelSelection(HOME_PANEL, panel.splitPaneRef);
  // Text quoted from the panel goes to this composer and no other.
  const quoteScope = `home:${useId()}`;

  /**
   * Resolves FALSE when no chat was started, which is ChatInput's signal to put
   * the box back exactly as the user left it — text, reference chips and pasted
   * images — since it wiped itself before this awaited anything.
   *
   * ⚠ The failure used to reach `console.error` and nothing else: the text
   * vanished and the Home screen sat unchanged (the 2026-09-10 QA run, F1). It
   * is now a toast in words for a person — see `startChatFailureNotice`.
   */
  const handleSubmit = async (e: React.FormEvent): Promise<boolean | void> => {
    const directComposerSubmit = takeDirectComposerSubmit(e);
    const customEvent = e as unknown as CustomEvent;
    const combinedTextFromInput = customEvent.detail?.value || '';
    const attachments = (customEvent.detail?.attachments ?? []) as UserAttachment[];
    const hasAttachments = attachments.length > 0;

    if ((combinedTextFromInput.trim() || hasAttachments) && !isCreatingSession) {
      const effortScope = draftReasoningScope(HOME_COMPOSER_DRAFT_KEY);
      const submittedEffort = getReasoningEffort(effortScope);
      const submittedMultiplex = getMultiplexDraft(effortScope);
      // F3. Before anything is consumed — the extension overrides below are
      // cleared as they are read — so a refused send leaves nothing behind but
      // the text, which `ChatInput` puts back when this resolves `false`.
      if (!(await confirmNewChatModel())) return false;

      const extensionConfigs = getExtensionConfigsWithOverrides(extensionsList);
      clearExtensionOverrides();
      setIsCreatingSession(true);
      e.preventDefault();

      try {
        const session = await createSession(workingDir, {
          extensionConfigs,
          allExtensions: extensionConfigs.length > 0 ? undefined : extensionsList,
          ...draftStartFields(draftDecisions, chatModelKey(currentProvider, currentModel)),
          confirmPublicDecisionModels: publicDecisionConfirm.confirm,
        });

        // The draft started with the chat; the next chat from Home starts with none.
        setDraftDecisions(null);
        adoptDraftReasoningEffort(effortScope, session.id, submittedEffort);
        await adoptMultiplexDraft(effortScope, session.id, submittedMultiplex);
        customEvent.detail?.onAcceptedSession?.(session.id);
        // Before the chat is shown, so its first frame has the tabs opened here.
        panelStore.adopt(HOME_PANEL, session.id);
        if (directComposerSubmit) holdInitialComposerSubmit(session.id, combinedTextFromInput);
        setView('pair', {
          resumeSessionId: session.id,
          initialMessage: combinedTextFromInput,
          initialAttachments: attachments,
        });
        return true;
      } catch (error) {
        setIsCreatingSession(false);
        // The person said no to "This chat will be public": nothing went wrong, and
        // the composer keeps the message.
        if (isPublicChatDeclined(error)) return false;
        console.error('Failed to create session:', error);
        toastError(startChatFailureNotice(error, { kept: true }));
        return false;
      }
    }
    // A second send while the first is still creating the chat: refused, so
    // the composer keeps it.
    return false;
  };

  return (
    // The split box as well (main.css, "THE ARTIFACT PREVIEW"): with the panel on screen it is the
    // grid a chat has, and without it the plain column this always was.
    <div
      ref={panel.splitPaneRef}
      {...panel.splitPaneProps}
      className="biorouter-home relative flex h-full min-h-0 flex-col bg-background-canvas"
    >
      {/* Home has no header row. The button floats at the column's right end, over the space the
          greeting leaves, except above a stacked panel: there it needs a row, or it and the
          window's own controls would lie on the panel's tabs. */}
      <div
        data-preview-area="header"
        className={cn(
          'z-[var(--z-sticky)] flex h-chrome items-center justify-end pr-4',
          panelAbove ? 'relative' : 'absolute right-0 top-0'
        )}
      >
        <PanelHeaderButton
          expanded={panelOpen}
          controls={panel.presented ? panelId : undefined}
          onToggle={panel.togglePanel}
        />
      </div>

      {/* overflow-y-auto is the last-resort guarantee: if a squeeze (tiny
          window + tall composer) leaves less than the heatmap's minimum box,
          the content scrolls instead of clipping or overlapping. */}
      <div
        data-preview-area="transcript"
        data-preview-transcript=""
        className="biorouter-home-content min-h-0 flex-1 overflow-y-auto overflow-x-hidden"
      >
        <SessionInsights />
      </div>

      <div
        data-preview-area="composer"
        className="biorouter-home-composer shrink-0 px-4 pb-6 sm:px-6"
      >
        <div className="mx-auto w-full max-w-measure-chat">
          {/* H3 — the same standing off-state note every chat's composer
              carries, on the same `mx-3` rails. Home is the route the app
              LAUNCHES on, and a switch turned off outside the app takes effect
              at a launch, so a note that only chats carried would first be
              seen after the user had already started one. The notices above a
              composer stack 4px apart (spec 3.7). */}
          <PrivacyTiersOffNote className="mx-3 mb-1" />
          <ChatInput
            sessionId={null}
            quoteScope={quoteScope}
            // Home's composer is left and come back to like a tab's: what it
            // holds — and a message whose start was still in flight when the
            // person clicked away, handed back if that start fails — is kept
            // under Home's key rather than dying with the component.
            draftKey={HOME_COMPOSER_DRAFT_KEY}
            handleSubmit={handleSubmit}
            // While the chat is being created, Send shows a spinner (the
            // composer's `LoadingConversation` state on a composer with no chat).
            chatState={isCreatingSession ? ChatState.LoadingConversation : ChatState.Idle}
            onStop={() => {}}
            initialValue=""
            setView={setView}
            totalTokens={0}
            accumulatedInputTokens={0}
            accumulatedOutputTokens={0}
            droppedFiles={[]}
            onFilesProcessed={() => {}}
            messagesLength={0}
            sessionCosts={undefined}
            toolCount={0}
            onWorkingDirChange={setWorkingDir}
            onOpenDecisionMonitors={() => setMonitorsOpen(true)}
            // DR-33: dictation here is judged with the decision models the start
            // will carry.
            draftDecisionSettings={draftDecisions?.settings ?? null}
          />
        </div>
      </div>
      {panel.presented && (
        <ArtifactChatProvider value={NO_CHAT}>
          <ArtifactViewer
            {...panel.viewerProps}
            surface="chat"
            id={panelId}
            quoteScope={quoteScope}
            workingDir={workingDir}
          />
        </ArtifactChatProvider>
      )}
      <DraftMonitorsDialog
        open={monitorsOpen}
        onOpenChange={setMonitorsOpen}
        provider={currentProvider}
        model={currentModel}
        draft={draftDecisions}
        onDraftChange={setDraftDecisions}
      />
      {publicDecisionConfirm.dialog}
    </div>
  );
}
