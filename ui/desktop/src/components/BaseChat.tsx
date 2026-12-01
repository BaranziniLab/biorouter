import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate, useSearchParams } from 'react-router-dom';
import { SearchView } from './conversation/SearchView';
import ProgressiveMessageList from './ProgressiveMessageList';
import { PendingToolCallList } from './PendingToolCallCard';
import { MainPanelLayout } from './Layout/MainPanelLayout';
import ChatInput from './ChatInput';
import { AgentCapabilityControls } from './agentControls/AgentCapabilityControls';
import { deriveWorkingDirLocked } from './bottom_menu/DirSwitcher';
import { ScrollArea, ScrollAreaHandle } from './ui/scroll-area';
import { useFileDrop } from '../hooks/useFileDrop';
import { selectBilledTokens } from '../utils/billedTokens';
import { artifactRefreshTarget } from '../utils/artifactRefresh';
import { imageExtensionAlternation } from '../utils/imageFormats';
import { useArtifactPanelAccess } from './artifacts/useArtifactPanelAccess';
import { mostCompleteBilledTokens } from '../utils/usageAccounting';
import { Message, type Session } from '../api';
import type { UserAttachment } from '../types/message';
import {
  getProviderMetadata,
  modelSupportedInputMimeTypes,
  modelSupportsVision,
} from './settings/models/modelInterface';
import { ChatState } from '../types/chatState';
import { ChatType } from '../types/chat';
import { DEFAULT_CHAT_TITLE } from '../contexts/ChatContext';
import { useIsMobile } from '../hooks/use-mobile';
import { useSidebar } from './ui/sidebar';
import { cn } from '../utils';
import { useChatStream } from '../hooks/useChatStream';
import { useArtifactLiveRefresh } from '../hooks/useArtifactLiveRefresh';
import { isRunningState } from '../hooks/chatStreamStore';
import { useNavigation } from '../hooks/useNavigation';
import { WorkflowHeader } from './WorkflowHeader';
import { WorkflowWarningModal } from './ui/WorkflowWarningModal';
import { NonPrivateModelDisclosureGate } from './privacy/NonPrivateModelDisclosureGate';
import { disclosureRequiredForTier, readDisclosureAcknowledgement } from './privacy/disclosureCopy';
import { PinnedModelNote } from './privacy/PinnedModelNote';
import { ChatCrewAccessBar } from './crew/access/ChatCrewAccessBar';
import { useChatCrewAccess } from './crew/access/chatCrewAccess';
import { useCrewResendHold } from './crew/access/crewResendHold';
import { PrivacyTiersOffNote } from './privacy/PrivacyTiersOffNote';
import { usePinnedModel } from './privacy/usePinnedModel';
import { useConfirmNewChatModel } from './privacy/useConfirmNewChatModel';
import { useModelAndProvider, type ChangeModelOptions } from './ModelAndProviderContext';
import { modelDisplayName } from './bottom_menu/modelLabel';
import { PendingChatModelContext, useHeldChatModel } from './settings/models/pendingChatModel';
import type Model from './settings/models/modelInterface';
import { scanWorkflow } from '../workflow';
import { useCostTracking, type ModelCostRow } from '../hooks/useCostTracking';
import { useDiverge } from '../hooks/useDiverge';
import WorkflowActivities from './workflows/WorkflowActivities';
import { useToolCount } from './alerts/useToolCount';
import { Button } from './ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/Tooltip';
import { AlertCircle, Terminal } from './icons/app-icons';
import { ChatSummaryRail } from './summary/ChatSummaryRail';
import { SummaryHeaderButton } from './summary/SummaryHeaderButton';
import { summaryCopy } from './summary/copy';
import { collectCodeDelta } from './summary/codeDelta';
import { useSessionTodos } from '../hooks/useSessionTodos';
import { useSessionSubagents } from '../hooks/useSessionSubagents';
import { useSessionDecisions } from '../hooks/useSessionDecisions';
import { MonitorsDialog } from './decisions/MonitorsDialog';
import { PhaseGateDialog } from './decisions/PhaseGateDialog';
import {
  decisionHistoryArtifact,
  firedMonitorIds,
  type DecisionGateSource,
  type DecisionHistoryFilter,
} from '../utils/sessionDecisions';
import { isActiveStatus, openSubagentTab, type PhaseStatus } from '../utils/sessionSubagents';
import { summaryRailChat, useSummaryRail } from '../hooks/useSummaryRail';
import { useLoadingChat } from './summary/useLoadingChat';
import { composerFollowsUp, useFirstSend } from './summary/useFirstSend';
import { FirstSendTranscript } from './summary/FirstSendTranscript';
import { useTranscriptFollow, useTranscriptSettle } from './summary/useTranscriptFollow';
import { useLateRowHold } from './summary/useLateRowHold';
import { usePermissionRequestReveal } from './summary/usePermissionRequestReveal';
import { captureScrollAnchor, useColumnGlide } from '../hooks/useColumnGlide';
import { DUR, EASE_OUT, isWindowResizing, prefersReducedMotion } from '../styles/motion';
import { Note } from './ui/note';
import { InfoTip } from './ui/info-tip';
import { EmptyState } from './ui/empty-state';
import type { ArtifactPanelPresentedChange } from './artifacts/useArtifactPanel';
import { createArtifactRenderRepairMessage, getTextContent } from '../types/message';
import ParameterInputModal from './ParameterInputModal';
import { substituteParameters } from '../utils/providerUtils';
import CreateWorkflowFromSessionModal from './workflows/CreateWorkflowFromSessionModal';
import CreateEditWorkflowModal from './workflows/CreateEditWorkflowModal';
import { DiagnosticsModal } from './ui/Diagnostics';
import { toastSuccess } from '../toasts';
import { Workflow } from '../workflow';
import { createSession } from '../sessions';
import {
  adoptDraftReasoningEffort,
  draftReasoningScope,
  getReasoningEffort,
} from '../store/reasoningEffort';
import { getInitialWorkingDir } from '../utils/workingDir';
import { useConfig } from './ConfigContext';
import { useTerminalDock } from '../contexts/TerminalDockContext';
import { runInTerminal } from '../utils/terminalRunChannel';
import { isBrowserSurface } from '../utils/surface';
import { SessionNamePill } from './SessionNamePill';
import { useBoundAffiliation } from './privacy/useBoundAffiliation';
import { getSessionTitlePadding } from './Layout/TitlebarControls';
import { renameSessionOptimistically } from '../utils/sessionNameSync';
import { toastError, toastWarning } from '../toasts';
import { errorMessage } from '../utils/conversionUtils';
import { startChatFailureNotice } from '../utils/startChatFailure';
import { restoreComposerText } from '../utils/composerRestore';
import { composerDraftKeyForTab, existingChatComposerDraftKey } from '../utils/composerDrafts';
import { Greeting } from './common/Greeting';
import { navigateToRoute } from '../utils/navigationUtils';
import { unwrapGuardrailFrameInContent } from '../utils/guardrailFrame';
import ArtifactViewer from './artifacts/ArtifactViewer';
import { useArtifactPanel } from './artifacts/useArtifactPanel';
import InAppTerminalDock from './InAppTerminalDock';
import {
  ChatTurnError,
  placeTurnError,
  StoredTurnErrorRetryContext,
} from './conversation/ChatTurnError';
import { ChatTurnStopped } from './conversation/ChatTurnStopped';
import { transcriptEndsStopped } from './conversation/turnStoppedNotice';
import { latestUsageLimitNoticeKey } from './conversation/usageLimitTranscript';
import type { ArtifactRenderError } from './artifacts/ArtifactViewer';
import type { ArtifactSource } from './artifacts/artifactTypes';
import type { LiveBrowserShare } from './artifacts/WebPagePreview';
import {
  artifactSourceFromResourceLink,
  artifactSourceFromResource,
  basenameFromPath,
  fileArtifactPathsFromToolCall,
} from './artifacts/artifactUtils';
import { referencedFilePaths } from './artifacts/artifactFileProvenance';
import {
  useFileLinkExistences,
  type FileLinkExistence,
  type FilePathCheckRequest,
} from './artifacts/fileLinkStatus';
import type {
  CallToolResponse,
  Content,
  EmbeddedResource,
  ProviderDetails,
  RawResource,
  ResourceContents,
} from '../api';
import {
  CHAT_COLUMN_CHROME,
  SIDEBAR_COMPACT_WIDTH as SIDEBAR_COMPACT_TITLE_WIDTH,
} from './Layout/yieldLadder';
import { SubagentComposerSlot } from './subagent/SubagentComposerSlot';
import { composerSlotMode, subagentComposerKind } from './subagent/subagentReadOnly';
import { SubagentTabHeader } from './subagent/SubagentTabHeader';
import { subagentTranscript } from './subagent/subagentTranscript';
import { FolderRequesterContext } from './folderAccessCopy';
import { subagentRoleOf } from './sessions/historyRow';
import { extractKnowledgeBases, useSubagentSession } from './subagent/useSubagentSession';
import { isDecisionProvider } from './decisions/decisionWire';
import { DraftMonitorsDialog } from './decisions/DraftMonitorsDialog';
import {
  chatModelKey,
  draftStartFields,
  useDraftDecisionSettings,
  type DraftDecisionSettings,
} from './decisions/draftDecisionSettings';
import { usePublicDecisionConfirm } from './decisions/usePublicDecisionConfirm';
import { isPublicChatDeclined, type DecisionSettings } from '../utils/sessionDecisions';
import { usePrivacyBasis } from './privacy/usePrivacyBasis';
import { privacyBasisTip } from './decisions/decisionWords';
import { useChatGroups } from '../contexts/ChatGroupsContext';

// How long after the agent last worked a render failure is still treated as part
// of the current exchange (and worth auto-fixing). A figure the agent just made
// usually errors within a second or two of finishing; a failure that surfaces
// well after this window almost always means the user is managing an artifact
// from a finished conversation — reopening an old figure, editing an app's code,
// deleting it — and must not silently resume the chat.
const ARTIFACT_REPAIR_ACTIVE_GRACE_MS = 15_000;
// The image half of this alternation is generated from `utils/imageFormats`, so
// adding a format cannot leave prose discovery behind. The non-image half stays
// a literal: it is a deliberately closed list, not a mirror of another set.
//
// Anchors a path may start with — absolute, home-relative, dot-relative, a
// Windows drive, a UNC share, or a `file://` URI.
const ARTIFACT_PATH_ANCHOR = String.raw`(?:file://|~[\\/]|\.{1,2}[\\/]|[a-z]:[\\/]|/|\\\\)`;
// What may follow the path before the sentence resumes.
const ARTIFACT_PATH_TAIL = String.raw`(?=$|[\s)\]},;]|[.!?](?=$|[\s)\]},;]))`;
const ARTIFACT_PATH_BODY = String.raw`[^\s)\]}\x60"'<>]`;
// ⚠ **A DIRECTORY is recognised by its trailing slash, and by nothing else.**
// Four sibling files named in prose were offered as artifacts while the folder
// holding them was not, because the only shape this matched was `.` plus an
// extension from the closed list above. Everything downstream already handles a
// folder — `looksLikePreviewableFile` accepts one, the main process stats the
// path and answers `kind: 'directory'`, and the panel has `DirectoryTreePreview`
// — so the whole gap was here, in collection.
//
// The temptation is to accept any extensionless path. Do not: `/usr/bin`,
// `/dev/null` and half the command lines in a transcript are indistinguishable
// from an extensionless file, and every one of them would become a tab. A
// trailing slash is what the assistant actually writes when it means a folder,
// and it is unambiguous.
const PREVIEWABLE_TEXT_ARTIFACT_RE = new RegExp(
  String.raw`(?<![^\s(\[{])${ARTIFACT_PATH_ANCHOR}(?:` +
    // A file: named extension, optionally followed by a line/fragment suffix.
    String.raw`${ARTIFACT_PATH_BODY}+\.(?:` +
    `html?|${imageExtensionAlternation()}|` +
    String.raw`pdf|docx|xlsx|pptx|ipynb|sql|md|qmd|rmd|txt|log|json|csv|tsv|ya?ml|toml|xml|css|ts|tsx|js|jsx|py|r|rs|go|java|c|cpp|h|hpp)(?::\d+|#L\d+|%[^\s)\]}\x60"'<>.,!?;]*)?` +
    // …or a directory, which is any path that ends in a separator. The file
    // branch is first so `/work/out/plot.png` is never truncated to `/work/out/`.
    String.raw`|${ARTIFACT_PATH_BODY}*[\\/]` +
    String.raw`)${ARTIFACT_PATH_TAIL}`,
  'gi'
);

// Whether an artifact render failure should be fed back to the agent to fix.
//
// Only when the conversation is live: a turn is running (any non-idle state that
// is not merely reloading a saved session), or one finished within the grace
// window. Once the chat has been quiet longer than that it is treated as over,
// so a failure surfacing from the user reopening an old figure, editing an app's
// code, or deleting it does NOT silently resume the chat to "repair" it.
export function shouldAutoRepairArtifact(
  chatState: ChatState,
  lastAgentActiveAt: number,
  now: number
): boolean {
  if (chatState !== ChatState.Idle && chatState !== ChatState.LoadingConversation) {
    return true;
  }
  return now - lastAgentActiveAt < ARTIFACT_REPAIR_ACTIVE_GRACE_MS;
}

// The artifact side panel's ONE automatic open trigger, as a pure decision.
//
// Triggers for the panel are, exhaustively: (1) THIS decision — auto-open on the
// newest previously-unseen artifact of a LIVE turn — applied by the effect that
// calls it; and (2) explicit user clicks on an artifact card or the panel's tab
// strip (`handleOpenArtifact` invoked directly), which are never automatic.
//
// The invariant this protects: reopening / replaying a SAVED session must not
// spring the panel. The first time a session's transcript is in hand we SNAPSHOT
// its existing artifacts as already-known and open nothing; only artifacts that
// appear AFTER that baseline — i.e. produced by a live turn in this session —
// auto-open. `wait` defers the snapshot until a saved transcript has hydrated
// (it loads 0 → N atomically), so a reopened chat's history is captured by the
// baseline instead of looking new. Re-runs after the scan are idempotent: an
// artifact already in `knownKeys` (a tab switch, a re-render, a state change)
// never re-opens.
export type ArtifactAutoOpenDecision =
  | { action: 'wait' }
  | { action: 'snapshot'; knownKeys: Set<string> }
  | { action: 'none' }
  | { action: 'bank'; knownKeys: Set<string> }
  | { action: 'open'; openIndex: number; knownKeys: Set<string> };

export function decideArtifactAutoOpen(params: {
  scanDone: boolean;
  knownKeys: ReadonlySet<string>;
  reportedMessageCount: number;
  loadedMessageCount: number;
  artifactKeys: readonly string[];
  /**
   * The mentioned-file existence gate has not settled, so `artifactKeys` is a
   * PARTIAL list. Required rather than optional: a caller that forgets it takes
   * a baseline mid-sweep, and every path confirmed a moment later then reads as
   * newly created — springing the panel on a reopened saved session, which is
   * the exact failure the snapshot exists to prevent.
   */
  gatePending: boolean;
  suppressedKeys?: ReadonlySet<string>;
}): ArtifactAutoOpenDecision {
  const {
    scanDone,
    knownKeys,
    reportedMessageCount,
    loadedMessageCount,
    artifactKeys,
    gatePending,
    suppressedKeys,
  } = params;

  if (!scanDone) {
    // A saved session that claims messages but has not hydrated its transcript
    // yet: snapshotting now would bank an empty baseline and then treat the
    // whole history as "new", springing the panel on reopen. Defer the baseline.
    // A gate still resolving is the same hazard on a shorter timescale.
    if ((reportedMessageCount > 0 && loadedMessageCount === 0) || gatePending) {
      return { action: 'wait' };
    }
    return { action: 'snapshot', knownKeys: new Set(artifactKeys) };
  }

  let openIndex = -1;
  const nextKnown = new Set(knownKeys);
  artifactKeys.forEach((key, index) => {
    if (nextKnown.has(key)) return;
    nextKnown.add(key);
    if (suppressedKeys?.has(key)) return;
    openIndex = index; // the newest unseen artifact wins
  });

  if (openIndex < 0) {
    return nextKnown.size === knownKeys.size
      ? { action: 'none' }
      : { action: 'bank', knownKeys: nextKnown };
  }
  return { action: 'open', openIndex, knownKeys: nextKnown };
}

export function keepCurrentLiveAppPreview(
  current: ArtifactSource | null,
  candidate: ArtifactSource
): boolean {
  const target = artifactRefreshTarget(current);
  return (
    candidate.kind === 'html' &&
    target?.startsWith('app:') === true &&
    candidate.sourceUri === `ui://agent-drafter/${target.slice(4)}`
  );
}

const OFFICE_PREVIEW_EXTENSIONS = new Set(['.pdf', '.docx', '.xlsx', '.pptx']);
const AUXILIARY_PREVIEW_EXTENSIONS = new Set([
  '.c',
  '.cpp',
  '.go',
  '.h',
  '.hpp',
  '.java',
  '.js',
  '.jsx',
  '.log',
  '.py',
  '.r',
  '.rs',
  '.sql',
  '.ts',
  '.tsx',
]);

function pathExtension(path: string): string {
  return (
    path
      .toLowerCase()
      .split(/[?#]/, 1)[0]
      .match(/\.[^./\\]+$/)?.[0] ?? ''
  );
}

/** Keep an active office document selected while a turn emits source or log receipts. */
export function shouldPreserveOfficePreview(
  current: ArtifactSource | null,
  candidate: ArtifactSource
): boolean {
  return (
    current?.kind === 'file' &&
    OFFICE_PREVIEW_EXTENSIONS.has(pathExtension(current.path)) &&
    candidate.kind === 'file' &&
    AUXILIARY_PREVIEW_EXTENSIONS.has(pathExtension(candidate.path))
  );
}

/**
 * Session filter for BROADCAST window events.
 *
 * Several chat events are dispatched on `window`, which every mounted BaseChat
 * hears. That is latent on /pair today (one BaseChat) but tabbed chat mounts N on
 * /pair — at which point an unfiltered listener lets chat A drive chat B.
 *
 * The predicate is deliberately LENIENT: an event that carries no sessionId
 * is treated as a true broadcast and handled by everyone. That keeps any
 * dispatcher we haven't updated (or one outside this repo) working exactly as it
 * does today. Every in-app dispatcher of these events now sets `sessionId`, so
 * the lenient branch is a back-compat path, not the normal one.
 *
 * @param detail the CustomEvent detail, if any
 * @param sessionId the listening BaseChat's own session
 */
export function isEventForSession(
  detail: { sessionId?: string | null } | null | undefined,
  sessionId: string
): boolean {
  if (detail?.sessionId && detail.sessionId !== sessionId) return false;
  return true;
}

/** Delay before scrolling, so appended content has rendered first. */
export const SCROLL_TO_BOTTOM_DELAY_MS = 200;

/**
 * Builds the 'scroll-chat-to-bottom' listener for one chat. Extracted from the
 * effect so two of them can be registered on a real window in a test without
 * mounting two whole BaseChats — the exported factory IS what the effect uses,
 * so the guard under test cannot drift from the guard that ships.
 */
/**
 * Ask THIS chat to return to the bottom of its transcript.
 *
 * Deliberately routed through the same 'scroll-chat-to-bottom' broadcast that
 * MCP UI prompt actions use, rather than poking `scrollRef` directly: that path
 * already carries the session filter and the SCROLL_TO_BOTTOM_DELAY_MS wait for
 * appended content to render, both of which a second, parallel mechanism would
 * have to reimplement and could then drift from.
 */
export function requestScrollToBottom(sessionId: string): void {
  // A chat with no session id yet has no transcript to return to, and an empty
  // id is FALSY — `isEventForSession` would read it as an un-addressed
  // broadcast and every other mounted chat would obey it. Tabs and split panes
  // mount N chats at once, so that is a background pane the user was reading
  // being yanked to the bottom. Drop it at the sender: the lenient branch in
  // `isEventForSession` is deliberate back-compat for dispatchers outside this
  // repo and must keep working, so the guard belongs here, not there.
  if (!sessionId) return;
  window.dispatchEvent(new CustomEvent('scroll-chat-to-bottom', { detail: { sessionId } }));
}

/**
 * The user's own submit ALWAYS returns them to the bottom.
 *
 * `handleRenderingComplete` (`useTranscriptSettle`) scrolls only while
 * `isFollowing`, which scrolling up clears (see ui/scroll-area.tsx). So a user
 * reading back through history who then typed a message was left stranded
 * mid-transcript, with no evidence of where their prompt had landed.
 *
 * This is scoped to the SUBMIT, not to incoming content, which is the whole
 * point: a user who scrolls up mid-stream must still NOT be yanked down by the
 * agent's tokens. Their own send is the one act that unambiguously means "show
 * me the live end of the conversation again".
 *
 * Returns the submit's own verdict (see `ChatStreamController.handleSubmit`):
 * FALSE when the store refused the message silently and whoever typed it still
 * owns it. Discarding that answer here is how a queued message used to vanish
 * on the drain, so the value is forwarded rather than swallowed. A submit that
 * predates the contract and resolves `undefined` counts as accepted.
 */
export function submitAndReturnToBottom<A>(
  deps: {
    sessionId: string;
    submit: (text: string, attachments?: A) => void | Promise<boolean | void>;
  },
  textValue: string,
  attachments?: A
): Promise<boolean> {
  const submitted = deps.submit(textValue, attachments);
  requestScrollToBottom(deps.sessionId);
  return Promise.resolve(submitted).then((accepted) => accepted !== false);
}

export function createScrollToBottomHandler(deps: {
  sessionId: string;
  scrollToBottom: () => void;
}): (event: Event) => void {
  return (event: Event) => {
    const detail = (event as CustomEvent<{ sessionId?: string | null }>).detail;
    if (!isEventForSession(detail, deps.sessionId)) return;
    setTimeout(() => deps.scrollToBottom(), SCROLL_TO_BOTTOM_DELAY_MS);
  };
}

export interface SessionDivergedDetail {
  /** The session diverged FROM — see createSessionDivergedHandler. */
  sessionId?: string | null;
  newSessionId: string;
  shouldStartAgent?: boolean;
  editedMessage?: string;
}

/**
 * Builds the 'session-diverged' listener for one chat.
 *
 * The predicate matches on the ORIGIN session (detail.sessionId), NOT on
 * detail.newSessionId: diverging mints a brand-new session, so newSessionId
 * belongs to no currently-mounted BaseChat and matching on it would select
 * nobody. The chat that should navigate is the one the user diverged from,
 * which is the dispatching ChatStreamController's own session
 * (chatStreamStore.tsx, ChatStreamController.onMessageUpdate).
 *
 * Without the guard, every mounted BaseChat calls navigate() to the same URL —
 * N racing navigations once more than one chat is on screen.
 */
export function createSessionDivergedHandler(deps: {
  sessionId: string;
  navigate: (to: string, options: { state: Record<string, unknown> }) => void;
}): (event: Event) => void {
  return (event: Event) => {
    const detail = (event as CustomEvent<SessionDivergedDetail>).detail;
    if (!isEventForSession(detail, deps.sessionId)) return;
    const { newSessionId, shouldStartAgent, editedMessage } = detail;

    const params = new URLSearchParams();
    params.set('resumeSessionId', newSessionId);
    if (shouldStartAgent) {
      params.set('shouldStartAgent', 'true');
    }

    deps.navigate(`/pair?${params.toString()}`, {
      state: {
        disableAnimation: true,
        initialMessage: editedMessage,
      },
    });
  };
}

function isEmbeddedResource(content: Content): content is EmbeddedResource {
  return 'resource' in content && typeof (content as Record<string, unknown>).resource === 'object';
}

function isResourceLink(content: Content): content is RawResource {
  return (
    !('resource' in content) &&
    'uri' in content &&
    typeof (content as Record<string, unknown>).uri === 'string'
  );
}

function getToolResultContent(toolResult: Record<string, unknown>): Content[] {
  const wrapped = toolResult as {
    status?: string;
    value?: CallToolResponse;
  };
  const response =
    wrapped.status === 'success'
      ? wrapped.value
      : (toolResult as unknown as CallToolResponse | undefined);
  if (!response || !Array.isArray(response.content)) return [];
  return (
    response.content
      .filter((item) => {
        const annotations = (item as { annotations?: { audience?: string[] } }).annotations;
        return !annotations?.audience || annotations.audience.includes('user');
      })
      // The artifact collector below reads resources and tool arguments rather
      // than text blocks, so nothing here shows the frame today. It is stripped
      // anyway so the rule holds for both copies of this extractor without a
      // reader having to work out which one renders text: no framed string
      // leaves a `getToolResultContent`.
      .map(unwrapGuardrailFrameInContent)
  );
}

function artifactKey(artifact: ArtifactSource) {
  switch (artifact.kind) {
    case 'html':
      return `html:${artifact.title}:${artifact.html.length}:${artifact.html.slice(0, 80)}`;
    case 'externalUrl':
      return `url:${artifact.url}`;
    case 'file':
      return `file:${artifact.path}`;
    case 'mcpResource': {
      const resource = artifact.resource as ResourceContents & { blob?: string };
      const textLength = 'text' in resource ? resource.text.length : 0;
      const blobLength = typeof resource.blob === 'string' ? resource.blob.length : 0;
      return `resource:${resource.uri}:${resource.mimeType ?? ''}:${textLength}:${blobLength}`;
    }
    case 'decisions':
      // One decision history tab per chat; never collected from a transcript.
      return `decisions:${artifact.sessionId}`;
  }
}

// Paths pulled out of assistant PROSE. `mentionedOnly` is the whole reason this
// is a separate function from the tool-call extractor: prose is a claim ("write
// it to `~/Desktop/spec.md` and tell me the path" names a file that has never
// existed), a successful tool call is a receipt. The flag follows the artifact
// to `applyMentionedFileGate`, which is what stops a claim becoming a card.
function collectTextArtifacts(text: string, workingDir?: string): ArtifactSource[] {
  return referencedFilePaths(text, workingDir, PREVIEWABLE_TEXT_ARTIFACT_RE).map((path) => ({
    kind: 'file',
    title: basenameFromPath(path),
    path,
    mentionedOnly: true,
  }));
}

/** The paths the gate has to ask about — the mentioned-only ones, in tab order. */
export function mentionedArtifactPaths(artifacts: readonly ArtifactSource[]): string[] {
  return artifacts.flatMap((artifact) =>
    artifact.kind === 'file' && artifact.mentionedOnly ? [artifact.path] : []
  );
}

/**
 * Existence gate for prose-derived file cards.
 *
 * The same extractor feeds chat links and this panel, and only the link half was
 * hardened: a path the assistant merely *suggested* still became a card, opened
 * in a tab, and rendered an error. Clicking it was already denied by the
 * main-process allowlist, so this is not a read hole — it is chrome a model (or
 * a prompt injection reaching one) can put in the user's panel, and a panel full
 * of dead cards is a panel nobody trusts.
 *
 * The rule is the link path's rule, unchanged: a dead path is never a card, **not
 * even for one frame**, so `checking` is excluded and a confirmed hit *upgrades*
 * to a card rather than a hit being walked back. `unchecked` — no bridge, on
 * `biorouter serve` or in a test — keeps the pre-existing behaviour of showing
 * everything, because "start hidden" there would mean the panel silently loses
 * every prose artifact it has ever had.
 *
 * A `present` verdict also CLEARS `mentionedOnly`: the file is on disk, so a read
 * failure after this point is a real disappearance and deserves the copy that
 * says so. Only an `unchecked` card keeps the flag.
 */
export function applyMentionedFileGate(
  artifacts: readonly ArtifactSource[],
  existenceOf: (path: string) => FileLinkExistence
): readonly ArtifactSource[] {
  // Identity is preserved when nothing is gated, so the common case (no prose
  // paths at all) does not churn the memo that feeds the panel.
  if (!artifacts.some((artifact) => artifact.kind === 'file' && artifact.mentionedOnly)) {
    return artifacts;
  }
  const kept: ArtifactSource[] = [];
  for (const artifact of artifacts) {
    if (artifact.kind !== 'file' || !artifact.mentionedOnly) {
      kept.push(artifact);
      continue;
    }
    switch (existenceOf(artifact.path)) {
      case 'present':
        kept.push({ ...artifact, mentionedOnly: undefined });
        break;
      case 'unchecked':
        kept.push(artifact);
        break;
      // 'checking' and 'missing' are not cards.
    }
  }
  return kept;
}

/**
 * The artifact list the panel renders: collected from the transcript, then
 * existence-gated.
 *
 * One hook rather than three memos at the call site, because the three steps are
 * a single contract — collect, ask about the prose half, drop what is not there
 * — and the defect this fixes was precisely a step of that contract existing for
 * one consumer and not the other. `gatePending` rides along because the panel's
 * one-time auto-open baseline must not be taken from a half-answered list.
 */
export function useSessionArtifacts(
  messages: Message[],
  workingDir?: string,
  streamingTextMessageIndex?: number
): { artifacts: readonly ArtifactSource[]; gatePending: boolean } {
  const collected = useMemo(
    () => collectArtifactsFromMessages(messages, workingDir, streamingTextMessageIndex),
    [messages, workingDir, streamingTextMessageIndex]
  );
  // Only the prose half is asked about. A path from a successful tool call is a
  // receipt, which beats a stat — and gating it would put a round trip in front
  // of the common case.
  const requests = useMemo<FilePathCheckRequest[]>(
    () =>
      mentionedArtifactPaths(collected).map((path) =>
        workingDir ? { path, workingDir } : { path }
      ),
    [collected, workingDir]
  );
  const existence = useFileLinkExistences(requests);
  const artifacts = useMemo(
    () => applyMentionedFileGate(collected, (path) => existence.of(path, workingDir)),
    [collected, existence, workingDir]
  );
  return { artifacts, gatePending: existence.pending };
}

function toolCallOf(content: {
  toolCall: Record<string, unknown>;
}): { name: string; arguments: unknown } | null {
  const call = content.toolCall as {
    status?: string;
    value?: { name?: string; arguments?: unknown };
  };
  if (call.status !== 'success' || typeof call.value?.name !== 'string') return null;
  return { name: call.value.name, arguments: call.value.arguments };
}

function isSuccessfulToolResult(toolResult: Record<string, unknown>): boolean {
  // `isError` is the wire spelling (rmcp serialises CallToolResult in
  // camelCase); `is_error` is kept for tolerance of any snake_case producer.
  const wrapped = toolResult as {
    status?: string;
    value?: { isError?: boolean; is_error?: boolean };
  };
  if (wrapped.status && wrapped.status !== 'success') return false;
  return wrapped.value?.isError !== true && wrapped.value?.is_error !== true;
}

// Auto Visualiser combined reports are served as `ui://dashboard/<slug>` resources
// (slug derived from the report title). Used to collapse a report the agent
// re-renders within one turn down to its final version.
const DASHBOARD_URI_PREFIX = 'ui://dashboard/';

/**
 * Distinguish file artifacts whose basenames collide.
 *
 * A folder artifact's tab label and its preview header are its basename only, so
 * two genuinely different folders — `/proj/a/data` and `/proj/b/data`, or the
 * `data/` created under two runs — both read as just "data". The artifact
 * IDENTITY is the full path, so they are correctly two tabs; but a reader
 * glancing at "data" cannot tell which is which and opens the wrong one, and any
 * mis-resolved path hides behind the expected basename. When a basename is
 * shared, widen each colliding label to the shortest trailing path suffix that
 * makes them unique (`a/data` vs `b/data`); the full path stays in the identity
 * and the hover tooltip.
 */
function disambiguateFileArtifactTitles(artifacts: ArtifactSource[]): ArtifactSource[] {
  const collisions = new Map<string, number>();
  for (const artifact of artifacts) {
    if (artifact.kind === 'file') {
      collisions.set(artifact.title, (collisions.get(artifact.title) ?? 0) + 1);
    }
  }
  if (![...collisions.values()].some((count) => count > 1)) return artifacts;

  const segmentsOf = (path: string) =>
    path
      .replace(/[/\\]+$/, '')
      .split(/[/\\]/)
      .filter(Boolean);
  const suffix = (segments: string[], depth: number) => segments.slice(-depth).join('/');

  // Per colliding basename, find the smallest suffix depth that separates the group.
  const groups = new Map<string, number[]>();
  artifacts.forEach((artifact, index) => {
    if (artifact.kind === 'file' && (collisions.get(artifact.title) ?? 0) > 1) {
      const arr = groups.get(artifact.title) ?? [];
      arr.push(index);
      groups.set(artifact.title, arr);
    }
  });

  const result = artifacts.slice();
  for (const indices of groups.values()) {
    const segs = indices.map((i) => segmentsOf((result[i] as { path: string }).path));
    const maxDepth = Math.max(...segs.map((s) => s.length));
    let depth = 2;
    while (depth < maxDepth) {
      const labels = segs.map((s) => suffix(s, depth));
      if (new Set(labels).size === labels.length) break;
      depth += 1;
    }
    indices.forEach((i, k) => {
      const label = suffix(segs[k], depth);
      if (label) result[i] = { ...result[i], title: label } as ArtifactSource;
    });
  }
  return result;
}

export function collectArtifactsFromMessages(
  messages: Message[],
  workingDir?: string,
  streamingTextMessageIndex?: number
): ArtifactSource[] {
  const artifacts: ArtifactSource[] = [];
  const seen = new Set<string>();
  const visibleToolCalls = new Map<string, { name: string; arguments: unknown }>();
  // Where each file path landed, so a prose mention can be promoted in place by
  // the tool call that later proves it. Indices are stable: artifacts are only
  // ever appended or replaced, never spliced.
  const fileArtifactSlot = new Map<string, number>();
  const addArtifact = (artifact: ArtifactSource | null) => {
    if (!artifact) return;
    const key = artifactKey(artifact);
    if (seen.has(key)) return;
    seen.add(key);
    artifacts.push(artifact);
    if (artifact.kind === 'file') fileArtifactSlot.set(artifact.path, artifacts.length - 1);
  };

  // A path is not a mere mention once a successful tool call has written it —
  // even though the prose naming it was collected first and won the dedupe. Drop
  // the flag rather than the entry, so the card keeps its position in tab order
  // and skips the existence gate it no longer needs.
  const confirmWritten = (path: string): boolean => {
    const slot = fileArtifactSlot.get(path);
    if (slot === undefined) return false;
    const existing = artifacts[slot];
    if (existing.kind === 'file' && existing.mentionedOnly) {
      artifacts[slot] = { ...existing, mentionedOnly: undefined };
    }
    return true;
  };

  for (const [messageIndex, message] of messages.entries()) {
    if (message.role !== 'assistant' || message.metadata?.userVisible === false) continue;
    if (messageIndex !== streamingTextMessageIndex) {
      for (const artifact of collectTextArtifacts(getTextContent(message), workingDir)) {
        addArtifact(artifact);
      }
    }
    for (const content of message.content) {
      if (content.type !== 'toolRequest') continue;
      const call = toolCallOf(content);
      if (call) visibleToolCalls.set(content.id, call);
    }
  }

  // A report the agent re-renders within one turn — a double `render_dashboard`
  // call, or an in-turn refine — must surface as ONE card (its final version), not
  // a stack of superseded drafts. `addArtifact` only dedupes byte-identical content
  // (artifactKey is content-based), so a refined re-render — same `ui://dashboard/`
  // URI, different bytes — slips through as a second artifact, inflating the
  // Artifacts count and flipping the panel from the draft to the final. Collapse
  // per (turn, dashboard URI), last render wins. Scoped to the same turn so a
  // dashboard the user deliberately refines in a LATER turn stays its own entry.
  let turnIndex = 0;
  const dashboardSlotByKey = new Map<string, number>();

  for (const message of messages) {
    if (message.role === 'user' && message.metadata?.userVisible !== false) turnIndex += 1;
    for (const content of message.content) {
      if (content.type !== 'toolResponse') continue;
      const call = visibleToolCalls.get(content.id);
      if (!call) continue;

      // A `ui://` resource carries its own preview; a written file only leaves
      // its path behind, in the arguments of the call that created it (for a
      // Code Execution script, in the result's record of the calls it made).
      if (isSuccessfulToolResult(content.toolResult)) {
        for (const path of fileArtifactPathsFromToolCall(
          call.name,
          call.arguments,
          workingDir,
          content.toolResult
        )) {
          if (confirmWritten(path)) continue;
          addArtifact({ kind: 'file', title: basenameFromPath(path), path });
        }
      }

      for (const resultContent of getToolResultContent(content.toolResult)) {
        const artifact = isEmbeddedResource(resultContent)
          ? artifactSourceFromResource({ ...resultContent, type: 'resource' as const }, 'Artifact')
          : isResourceLink(resultContent)
            ? artifactSourceFromResourceLink(resultContent)
            : null;
        if (!artifact) continue;

        const uri = isEmbeddedResource(resultContent)
          ? (resultContent.resource as { uri?: string } | undefined)?.uri
          : undefined;
        if (uri?.startsWith(DASHBOARD_URI_PREFIX)) {
          const slotKey = `${turnIndex}:${uri}`;
          const slot = dashboardSlotByKey.get(slotKey);
          if (slot !== undefined) {
            // Same report, re-rendered this turn: replace the earlier draft in place.
            seen.delete(artifactKey(artifacts[slot]));
            artifacts[slot] = artifact;
            seen.add(artifactKey(artifact));
            continue;
          }
          const before = artifacts.length;
          addArtifact(artifact);
          // Only claim the slot if it actually landed (a cross-turn byte-identical
          // copy is dropped by `seen`, and must not shadow a later real render).
          if (artifacts.length > before) dashboardSlotByKey.set(slotKey, artifacts.length - 1);
          continue;
        }

        addArtifact(artifact);
      }
    }
  }

  return disambiguateFileArtifactTitles(artifacts);
}

/**
 * Failure handling for the pre-session `createSession` submit: say so, in
 * `startChatFailureNotice`'s words, and answer `false` — the value the submit
 * handler must resolve with.
 *
 * The composer wipes itself synchronously on submit (ChatInput.performSubmit),
 * so when `createSession` rejects the message is already out of the box, and a
 * bare catch used to lose it silently. `false` is ChatInput's contract for "the
 * message was not taken": it hands the whole message — text, staged images,
 * dropped files — back through the composer's own identity, which for a new
 * chat is its TAB (`utils/composerDrafts.ts`). That is the one give-back, and
 * it is what makes the toast's "Your message was kept." true.
 *
 * ⚠ What this replaced, all measured on 1.90.4. It resolved `true` and gave the
 * message back itself: through a `restore-chat-input` BROADCAST addressed as
 * `''`, which every new tab's composer in every pane matched, so a failure in
 * one pane replaced the unsent draft in the other; and through `BaseChat`'s own
 * `keptMessage` state, which carried text only (the image was dropped under a
 * toast saying it was kept) and died with the tab on a tab switch or a trip to
 * Settings. The retry property #305 established — the second, third and nth
 * identical failure all keep the message — holds here because the draft is
 * spent by events (a send, the tab closing or binding), never by a clock.
 *
 * Returning the `false` from here, rather than beside the call, keeps the toast
 * that promises the message and the signal that keeps it in one expression.
 * Exported so it can be unit-tested without Electron.
 */
/**
 * W2-PRV-6 — bind a chat created from an unsent tab to the model picked for it
 * there, before its first message is sent. Resolves `true` when the chat may
 * receive the message: nothing was held (it runs the app-wide selection
 * `/agent/start` bound), or the per-chat bind landed. `false` when the bind was
 * refused or failed; `changeModel` has said why, and the message must not go to
 * a model the person did not choose.
 */
export async function bindHeldChatModel(
  sessionId: string,
  held: Model | null,
  changeModel: (sessionId: string, model: Model, options?: ChangeModelOptions) => Promise<boolean>
): Promise<boolean> {
  if (!held) return true;
  return changeModel(sessionId, held, { quiet: true });
}

/**
 * T3-SH-1 — may the first message of a chat started on a HELD model go out, as
 * far as the non-private-model disclosure is concerned (issue #56, DR-17
 * requirement 3: the disclosure comes before the first turn on such a model)?
 *
 * The two gates that show the dialog key on a PROVIDER: the app-level one on
 * the configured provider, this chat's on its bound one. A held pick is
 * neither until `bindHeldChatModel` binds it, and that runs in the same click
 * that sends the first message, so on a public held pick the dialog came up
 * over the answer (measured: sent 21:53:11, dialog 21:53:13, answer 21:53:14).
 * `BaseChat` now also passes the held pick to its gate, which puts the dialog
 * up as soon as the pick is made; this is the send's half of the same rule,
 * for a send that beats the dialog (the gate needs the daemon's answer first)
 * or a dialog that never came up.
 *
 * Resolves `false` while the disclosure is due and not acknowledged: the
 * message is handed back (the dialog is up, and after reading it the person
 * may choose another model rather than send). It is NOT sent once they
 * acknowledge, deliberately: an acknowledgement that doubles as "send" takes
 * that choice away. `true` otherwise: nothing is held, the model is private,
 * the disclosure was acknowledged, or the daemon could not say. That last one
 * is the answer every disclosure surface gives a failed fetch (no dialog can
 * be shown without the daemon's copy, `useDisclosure`); refusing here instead
 * would leave a message that can never be sent behind no visible reason.
 *
 * ⚠ The tier decides, never the chat's classification and never the master
 * privacy switch (`disclosureCopy.ts` says why). A provider the registry does
 * not know, or a registry that cannot be read, counts as public: towards
 * telling the person, as the gate itself does.
 */
export async function heldModelMayBeSent(
  held: Model | null,
  getProviders: (forceRefresh: boolean) => Promise<ProviderDetails[]>,
  readAcknowledgement: () => Promise<boolean | null> = readDisclosureAcknowledgement
): Promise<boolean> {
  if (!held?.provider) return true;
  let required = true;
  try {
    const providers = await getProviders(false);
    const match = providers.find((provider) => provider.name === held.provider);
    required = disclosureRequiredForTier(match?.metadata?.tier);
  } catch {
    required = true;
  }
  if (!required) return true;
  return (await readAcknowledgement()) !== false;
}

/**
 * DR-33 (design §4) — what a blank chat's start carries for the monitors drafted
 * before its first message: `decisionSettings`, `acceptPublicDecisionModels` only
 * while the person's acceptance names the model the chat starts on, and, with a
 * held pick, that model itself, so the daemon works out what the draft does to the
 * chat's tier against the model it will run on rather than the app-wide one the
 * start would otherwise bind (the held pick is bound again afterwards, a no-op).
 * Nothing for no draft, so a start without one is the request it always was.
 */
export function draftDecisionStartOptions(
  draft: DraftDecisionSettings | null,
  held: Model | null,
  appWide: { provider: string | null; model: string | null }
): {
  decisionSettings?: DecisionSettings;
  acceptPublicDecisionModels?: boolean;
  provider?: string;
  model?: string;
} {
  const startsOn = held
    ? chatModelKey(held.provider, held.name)
    : chatModelKey(appWide.provider, appWide.model);
  const fields = draftStartFields(draft, startsOn);
  if (!fields) return {};
  return held ? { ...fields, provider: held.provider, model: held.name } : fields;
}

export function handleCreateSessionError(err: unknown): false {
  // DR-33: the person said no to "This chat will be public". Nothing went wrong,
  // so nothing is reported; the message goes back to the composer all the same.
  if (isPublicChatDeclined(err)) return false;
  toastError(startChatFailureNotice(err, { kept: true }));
  return false;
}

/**
 * A mount-time auto-submit that was REFUSED. Hands the message to the composer,
 * which is where the user would look for it and one keystroke from re-sending.
 *
 * Unlike the composer's own submit, there is no local copy of this text to put
 * back: the message arrived as route/tab cargo and the composer never held it.
 * So the restore is a give-back, not a repair, and it is paired with a toast:
 * text appearing in an empty composer with no turn in the transcript is legible
 * only once the user knows the send did not happen.
 *
 * It goes through `restoreComposerText`, addressed by this chat's id — never a
 * new chat's, which has none; that case is refused at both ends (see
 * `utils/composerRestore.ts`). The composer MERGES it with what it holds, and
 * restages its image attachments from the files they name. It is a window event
 * with no buffering, so it only works if the composer is already listening: it
 * is, because ChatInput is a descendant of the component
 * whose effect calls this, React runs child effects before parent effects, and
 * every render that reaches the composer at all renders exactly one of them
 * (the `sessionLoadError` early return, the one branch with no composer, is
 * also the one where `session` is undefined and nothing is ever submitted).
 * Exported so it can be unit-tested without Electron.
 */
export function returnInitialMessageToComposer(ctx: {
  sessionId?: string | null;
  message: string;
  attachments?: UserAttachment[];
}): void {
  restoreComposerText({
    sessionId: ctx.sessionId ?? '',
    value: ctx.message,
    attachments: ctx.attachments ?? [],
  });
  toastWarning({
    title: 'Message not sent',
    msg: 'Biorouter could not send it while this chat was busy. It is back in the composer, ready to send.',
  });
}

/**
 * The mount-time auto-submit decision, lifted out of its effect so it can be
 * unit-tested. `BaseChatContent` is a ~2100-line component needing react-router
 * plus a dozen contexts, so mounting it to observe this is impractical (see the
 * note in BaseChat.sessionScope.test.ts); the effect below is now a thin call.
 *
 * Returns the new value for `hasAutoSubmittedRef`. A refusal still returns
 * `true`: this mount has spent its one attempt, and re-running the effect on
 * its next dependency change would be an unbounded retry loop.
 *
 * ORDERING IS LOAD-BEARING. `onConsumed` fires only on the branch that actually
 * submits, and only AFTER `submit` — never on the `!session` bail. The cargo
 * that supplied `initialMessage` (a chat tab's `pendingInitialMessage`) outlives
 * this component, so it must be dropped at the instant it is spent: any earlier
 * and a mount that bails on an unresolved session would throw away a legitimate
 * FIRST submission; any later (or never, which is what shipped) and every
 * remount of the tab re-sends it as a real agent turn.
 *
 * WHY THE CARGO IS SPENT ON A TIMER rather than on the verdict. `submit` now
 * answers whether it took the message (`ChatStreamController.handleSubmit`), and
 * a refused message must NOT be marked spent, because the cargo is then the
 * only durable copy of a message that was never sent. But the two answers are not
 * symmetric in time: a refusal is decided before the submit does any network
 * work, so it settles inside the microtask queue, while an acceptance does not
 * resolve until the whole TURN is over. Waiting for `true` would leave the cargo
 * live for the length of the turn, and a tab remount during it re-sends the
 * message. That is the 2026-07-18 duplicate-submission bug, which is worse
 * than the loss this closes. So: spend the cargo on the next MACROTASK unless a refusal
 * has already arrived. Nothing can remount a React tree inside a microtask
 * checkpoint (a commit needs a task, and React's scheduler posts one), so that
 * deadline does not widen the remount window at all.
 *
 * A refusal that somehow arrives LATE (after the deadline) still hands the text
 * to the composer. The cargo is gone by then, so the composer is the only copy,
 * which is the copy the user can act on.
 */
export function runInitialMessageAutoSubmit(args: {
  hasSession: boolean;
  hasAutoSubmitted: boolean;
  initialMessage?: string;
  initialAttachments?: UserAttachment[];
  shouldStartAgent: boolean;
  submit: (text: string, attachments?: UserAttachment[]) => void | Promise<boolean | void>;
  clearRouterState: () => void;
  onConsumed?: () => void;
  /** The submit refused the message and the caller still owns it. */
  onRefused?: (message: string, attachments?: UserAttachment[]) => void;
}): boolean {
  if (!args.hasSession || args.hasAutoSubmitted) {
    return args.hasAutoSubmitted;
  }

  if (args.initialMessage) {
    const message = args.initialMessage;
    const attachments = args.initialAttachments;
    const verdict = args.submit(message, attachments);

    let refused = false;
    let spent = false;
    const spendCargo = () => {
      if (refused || spent) return;
      spent = true;
      // Clear initialMessage + attachments from navigation state to prevent
      // re-sending on refresh. Only covers the router; not the tab record.
      args.clearRouterState();
      // Tell the owner the cargo is spent.
      args.onConsumed?.();
    };

    void Promise.resolve(verdict).then((accepted) => {
      // Only an explicit `false` is a refusal: a submit predating the contract
      // resolves `undefined` and must not be read as one.
      if (accepted !== false) return;
      refused = true;
      args.onRefused?.(message, attachments);
    });

    setTimeout(spendCargo, 0);
    return true;
  }

  if (args.shouldStartAgent) {
    args.submit('');
    return true;
  }

  return args.hasAutoSubmitted;
}

/**
 * #39 — which working directory a brand-new session (the pre-session /pair
 * composer) should be created with. The directory the user explicitly picked
 * in the composer's folder chip wins; only when they never picked one does
 * the app default apply. Exported for unit tests, matching this file's
 * exported-helper pattern (handleCreateSessionError, runInitialMessageAutoSubmit).
 */
export function resolveNewSessionWorkingDir(
  pending: string | null | undefined,
  fallback: string
): string {
  return pending && pending.trim() ? pending : fallback;
}

export function formatCompactNumber(value: number) {
  if (!Number.isFinite(value) || value <= 0) return '0';
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(value >= 10_000_000 ? 0 : 1)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(value >= 10_000 ? 0 : 1)}k`;
  return value.toLocaleString();
}

// Billed (accumulated) per-conversation token selection lives in
// utils/billedTokens (imported at the top of this file) and is re-exported so
// tests can keep importing pure BaseChat helpers from one place
// (BaseChat.artifacts.test.ts precedent).
export { selectBilledTokens };

/**
 * The summary's Tokens value, or `null` (an empty value) while it is not known:
 * the transcript is loading, or this chat's usage ledger has not answered. The
 * counters used to stand in until the ledger answered, and a ledger row with no
 * certified total then turned "2.2M" into "N/A" (vision V2-R5-5).
 */
export function summaryTokensValue({
  loading,
  ledgerSettled,
  billed,
}: {
  loading: boolean;
  ledgerSettled: boolean;
  billed: number | null;
}): string | null {
  if (loading || !ledgerSettled) return null;
  return billed === null ? 'N/A' : formatCompactNumber(billed);
}

/**
 * The summary's four figures. A figure the chat does not know yet is an empty
 * value, never a stand-in that is then replaced: nothing while the transcript
 * loads, and no Tokens until this chat's ledger has answered (V2-R5-5,
 * V2-R5-6).
 *
 * A chat created here for its first message (`newChat`, `useFirstSend`) is new
 * and empty, so its counts are its zeros from the send on, through its load.
 * Its Tokens wait for its own ledger, which needs its session: before that the
 * counters of no chat read "0", and the ledger then said "N/A" (V2-R8-2).
 */
export function summaryFigures({
  loading,
  newChat,
  hasSession,
  ledgerSettled,
  billed,
  toolCalls,
  artifacts,
  codeDelta,
}: {
  loading: boolean;
  newChat: boolean;
  hasSession: boolean;
  ledgerSettled: boolean;
  billed: number | null;
  toolCalls: number;
  artifacts: number;
  codeDelta: { added: number; removed: number };
}): {
  toolCalls: string | null;
  billedTokens: string | null;
  artifacts: string | null;
  codeDelta: { added: number; removed: number } | null;
} {
  const countsPending = loading && !newChat;
  return {
    toolCalls: countsPending ? null : toolCalls.toLocaleString(),
    billedTokens: summaryTokensValue({
      loading: loading || (newChat && !hasSession),
      ledgerSettled,
      billed,
    }),
    artifacts: countsPending ? null : artifacts.toLocaleString(),
    codeDelta: countsPending ? null : codeDelta,
  };
}

/** The legacy per-model cost map `ChatInput` still takes beside the rows. */
type FooterSessionCosts = ReturnType<typeof useCostTracking>['sessionCosts'];

/**
 * What the composer's footer may price. `CostTracker` prices the ledger's rows
 * or, when there are none, the accumulated counters at the current model's
 * rate, so handed the counters before this chat's ledger answered it showed
 * "$11.75" and then withdrew it (vision V2-R5-5). Until the ledger is in, it
 * gets nothing to price, and draws nothing.
 */
export function footerCostInputs({
  ready,
  tokenState,
  session,
  sessionCosts,
  modelRows,
}: {
  ready: boolean;
  tokenState?: {
    accumulatedInputTokens?: number | null;
    accumulatedOutputTokens?: number | null;
  } | null;
  session?: Pick<Session, 'accumulated_input_tokens' | 'accumulated_output_tokens'> | null;
  sessionCosts: FooterSessionCosts;
  modelRows: ModelCostRow[];
}): {
  accumulatedInputTokens?: number;
  accumulatedOutputTokens?: number;
  sessionCosts?: FooterSessionCosts;
  modelCostRows?: ModelCostRow[];
} {
  if (!ready) return {};
  return {
    accumulatedInputTokens:
      tokenState?.accumulatedInputTokens ?? session?.accumulated_input_tokens ?? undefined,
    accumulatedOutputTokens:
      tokenState?.accumulatedOutputTokens ?? session?.accumulated_output_tokens ?? undefined,
    sessionCosts,
    modelCostRows: modelRows,
  };
}

function metadataRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : null;
}

function recordedNestedToolCallCount(value: unknown): number {
  if (!Array.isArray(value)) return 0;
  return value.filter((candidate) => {
    const call = metadataRecord(candidate);
    return typeof call?.tool === 'string' && call.tool.trim().length > 0;
  }).length;
}

function droppedNestedToolCallCount(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : 0;
}

export function countSessionToolCalls(messages: Message[]): number {
  const requestsById = new Map<string, Array<{ index: number; name: unknown }>>();
  const responsesById = new Map<string, Array<{ index: number; toolResult: unknown }>>();
  const contents = messages.flatMap((message) => message.content);
  let total = 0;

  contents.forEach((content, index) => {
    if (content.type === 'toolRequest') {
      total += 1;
      const toolCall = metadataRecord(content.toolCall);
      const value = metadataRecord(toolCall?.value);
      const requests = requestsById.get(content.id) ?? [];
      requests.push({ index, name: value?.name });
      requestsById.set(content.id, requests);
    }
    if (content.type === 'toolResponse') {
      const responses = responsesById.get(content.id) ?? [];
      responses.push({ index, toolResult: content.toolResult });
      responsesById.set(content.id, responses);
    }
  });

  for (const [id, requests] of requestsById) {
    const responses = responsesById.get(id) ?? [];
    if (requests.length !== 1 || responses.length !== 1) continue;
    const [request] = requests;
    const [response] = responses;
    if (
      !request ||
      !response ||
      (request.name !== 'code_execution__execute_code' &&
        request.name !== 'multi_tool_use__execute_code') ||
      response.index <= request.index
    ) {
      continue;
    }
    const toolResult = metadataRecord(response.toolResult);
    const value = metadataRecord(toolResult?.value);
    const meta = metadataRecord(value?._meta);
    total += recordedNestedToolCallCount(meta?.['biorouter/tool-calls']);
    total += droppedNestedToolCallCount(meta?.['biorouter/tool-calls-dropped']);
  }

  return total;
}

/** Module-level, so the message list's memoised element keeps one identity. */
const isUserRow = (m: Message) => m.role === 'user';

/**
 * Is this BaseChat the window's focused chat, the one the app-level chat names?
 *
 * Off `/pair` there is no tab strip and this is the only chat on screen. On
 * `/pair` every group mounts the BaseChat of its own active tab, keyed by that
 * tab's id (`terminalKey`), so the focused one is the active group's active tab.
 * A focused group with no tab yet is a placeholder pane, which has no session.
 */
export function isFocusedChatPane(
  chatGroups: { activeTab: { tabId: string } | undefined } | null,
  terminalKey: string | undefined,
  sessionId: string
): boolean {
  if (chatGroups === null) return true;
  if (chatGroups.activeTab === undefined) return !sessionId;
  return chatGroups.activeTab.tabId === terminalKey;
}

/**
 * Mirror the FOCUSED chat into the app-level chat (rq2-107).
 *
 * The app-level chat scopes the window's one `KnowledgeProvider` (`App.tsx`), so
 * every composer's Knowledge list reads and writes the selection of whichever
 * chat it names; the sidebar highlight and `document.title` read it too. It used
 * to move only when a chat's NAME changed. A focused draft tab, which has no
 * session and no name, then left it on the chat focused before, and the draft's
 * Hide all wrote that other chat's hidden list. A background pane whose name
 * arrived late took it over the same way.
 *
 * Now the focused pane writes itself whenever it becomes focused, binds a session
 * or learns its name, a draft as `''` (machine scope, the default new chats
 * inherit), and a pane that is not focused never writes.
 */
export function useMirrorFocusedChat({
  focused,
  sessionId,
  sessionName,
  messages,
  workflow,
  setChat,
}: {
  focused: boolean;
  sessionId: string;
  sessionName: string | undefined;
  messages: Message[];
  workflow: Workflow | null | undefined;
  setChat: (chat: ChatType) => void;
}): void {
  // The transcript rides along as it stands when the chat is written, and does
  // not re-write the app-level chat on every streamed message.
  const transcript = useRef({ messages, workflow });
  transcript.current = { messages, workflow };
  useEffect(() => {
    if (!focused) return;
    setChat({
      ...transcript.current,
      sessionId,
      // Until the name has loaded, the default title (what a new chat reads as
      // in `ChatContext`), never the name of the chat focused before.
      name: sessionName || DEFAULT_CHAT_TITLE,
    });
  }, [focused, sessionId, sessionName, setChat]);
}

/**
 * Whether this surface has an in-app terminal at all. It is an Electron
 * capability: a `biorouter serve` page has no pty, and the web shim answers every
 * start with "In-app terminal is only available in Electron." SD-8 rules that a
 * control which can never work here is not offered, so in a browser the chat
 * shows no terminal toggle and no Run on a shell code block (rq2-088).
 */
function offersInAppTerminal(): boolean {
  return !isBrowserSurface();
}

/** The transcript's "Run in terminal" handler, or `null` where no terminal exists. */
export function runInTerminalWhereOffered<Handler>(handler: Handler): Handler | null {
  return offersInAppTerminal() ? handler : null;
}

/**
 * The chat header's terminal toggle, absent in a browser (`offersInAppTerminal`).
 * Pressed while the dock is open: the band's fill step (R-27), the same as the
 * summary button beside it.
 */
export function InAppTerminalHeaderButton({
  open,
  onToggle,
}: {
  open: boolean;
  onToggle: () => void;
}) {
  if (!offersInAppTerminal()) return null;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          onClick={onToggle}
          variant="ghost"
          shape="round"
          className={cn(
            'no-drag text-text-muted hover:text-text-default',
            open && 'bg-background-fill-strong text-text-default'
          )}
          aria-label={open ? 'Close in-app terminal' : 'Open in-app terminal'}
        >
          <Terminal />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{open ? 'Close terminal' : 'Open terminal'}</TooltipContent>
    </Tooltip>
  );
}

interface BaseChatProps {
  setChat: (chat: ChatType) => void;
  onMessageSubmit?: (message: string) => void;
  renderHeader?: () => React.ReactNode;
  customChatInputProps?: Record<string, unknown>;
  customMainLayoutProps?: Record<string, unknown>;
  contentClassName?: string;
  disableSearch?: boolean;
  showPopularTopics?: boolean;
  suppressEmptyState: boolean;
  /**
   * Skip the rotating greeting while keeping the rest of the empty state.
   *
   * For a pane that is going to be REPLACED rather than filled. A tabless
   * `/pair` is never a resting state — `useEmptyPairRedirect` either has cargo
   * in flight (a resume id, a parked launcher message, a workflow deeplink, a
   * session mid-create) or navigates to Home — so its placeholder pane exists
   * only until a real tab lands. `ChatGroupsShell` keys `BaseChat` on the tab
   * id, so that landing unmounts the placeholder and mounts a fresh
   * `<Greeting>`, which draws a NEW random sentence by design.
   *
   * The awaited `createSession` on those paths takes about a second, so the
   * placeholder's greeting was on screen long enough to be read before being
   * thrown away, and the user saw a heading arrive, vanish, and a different one
   * arrive after it. That is the same complaint
   * the first-frame fix in `use-text-animator` addressed, arriving by a second
   * route: one is a flash INSIDE a mount, this is a whole extra mount.
   *
   * Deliberately narrower than `suppressEmptyState`, which also removes the
   * composer. The composer is the one thing that must survive here, in case the
   * tab that was coming never arrives.
   */
  suppressGreeting?: boolean;
  sessionId: string;
  initialMessage?: string;
  initialAttachments?: UserAttachment[];
  /**
   * Called once, at the instant `initialMessage` is actually submitted, so the
   * owner can drop the cargo that supplied it. See the call site for why this
   * cannot be done by the owner on render.
   */
  onInitialMessageConsumed?: () => void;
  /** Optional: overrides the default rename behavior (which calls biorouterd updateSessionName). */
  onRenameSession?: (newName: string) => void;
  /** Notify parent when the underlying session object changes (e.g., biorouterd renamed it). */
  onSessionUpdate?: (
    session: { id: string; name: string; userSetName: boolean; workingDir?: string } | null
  ) => void;
  /** Whether this chat may resize the OS window to fit its artifact panel
   * (default true). A BaseChat is a session-scoped component, but
   * ensureArtifactPanelFits reaches for an app-scoped effect: with N chats
   * mounted, a BACKGROUND chat opening an artifact would resize the whole
   * Electron window out from under the focused one. Callers that mount more
   * than one BaseChat pass false for every chat that isn't focused. */
  allowWindowResize?: boolean;
  /** Whether the composer takes the keyboard focus when it mounts (default
   * true). A split passes false for every pane but the focused one; see
   * `ChatInput`'s `autoFocus`. */
  autoFocusComposer?: boolean;
  /**
   * Whether this chat may render its artifact preview panel (default true).
   *
   * "The preview panel follows the ACTIVE group" (spec §4). With N groups
   * mounted, every background group would otherwise render its own panel and the
   * window would fill with previews of chats nobody is looking at. Callers that
   * mount more than one BaseChat pass true for the focused chat only.
   *
   * This GATES THE RENDER, it does not clear the state: `presentedArtifact` and
   * the panel's tab stack live on untouched while the group is in the
   * background, so switching back restores the panel exactly as it was. That is
   * the whole reason the panel stays per-pane instead of being hoisted to a
   * window-level surface keyed by session — a hoist drops the artifact tab stack
   * on every group switch, and that regression is not acceptable.
   */
  artifactPanelEnabled?: boolean;
  /**
   * Renders the left-hand content of the existing 44px session header in place
   * of the SessionNamePill. The chat tab strip comes through HERE rather than
   * being mounted above BaseChat, and that is deliberate:
   *
   * renderSessionHeaderActions() (below, in this same header row) closes over
   * isTerminalDockOpen / reviewOpen / session — BaseChat-local state — and
   * cannot be hoisted cheaply. Threading the strip through the seam means the
   * actions never have to move. Mount a strip ABOVE BaseChat instead and you
   * get a strip row AND an actions row: two 44px bars.
   *
   * The header row carries a WebkitAppRegion:'drag' rect (on the strip's own
   * wrap, inset by a margin — see the header markup and #74); anything
   * interactive rendered here must declare no-drag on itself (R1, measured
   * 2026-07-16 — the gesture does reach the DOM, but only for no-drag
   * children).
   */
  renderSessionTitle?: () => React.ReactNode;
  /**
   * Scopes the in-app terminal to THIS chat tab. The /pair shell passes the
   * tab's id, so each tab has its own terminal (its own open/hidden state and
   * its own panes) and switching tabs switches which terminal you see. Falls
   * back to sessionId for the surfaces that mount a single BaseChat with no
   * TerminalDockProvider (/extensions, the Hub), where it is only
   * ever compared against itself.
   */
  terminalKey?: string;
}

function BaseChatContent({
  setChat,
  renderHeader,
  customChatInputProps = {},
  customMainLayoutProps = {},
  sessionId,
  initialMessage,
  initialAttachments,
  onInitialMessageConsumed,
  suppressEmptyState,
  suppressGreeting = false,
  onRenameSession,
  onSessionUpdate,
  allowWindowResize = true,
  autoFocusComposer = true,
  artifactPanelEnabled = true,
  renderSessionTitle,
  terminalKey,
  onRetryLoad,
}: BaseChatProps & {
  /** Mount the chat again so the stream reloads a session that failed to load. */
  onRetryLoad: () => void;
}) {
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const scrollRef = useRef<ScrollAreaHandle>(null);
  const { extensionsList, getProviders } = useConfig();
  // Issue #56, DR-26. The bound model's institution, for the pill beside the
  // tier badge. Resolved by the daemon from a live instance, so a Versa module
  // repointed elsewhere loses Private and `ucsf` together.
  const boundAffiliation = useBoundAffiliation();
  // Per-session vision capability. The global ModelAndProviderContext tracks
  // the user's default model, but each chat session (especially with several
  // open at once) can be bound to a different provider/model. Look up vision support
  // against the session's own provider/model so attach gating reflects what
  // the session will actually use.
  const [sessionSupportsVision, setSessionSupportsVision] = React.useState<boolean | null>(null);
  const [sessionSupportedInputMimeTypes, setSessionSupportedInputMimeTypes] = React.useState<
    string[] | null | undefined
  >(undefined);

  const [hasStartedUsingWorkflow, setHasStartedUsingWorkflow] = React.useState(false);
  const [hasNotAcceptedWorkflow, setHasNotAcceptedWorkflow] = useState<boolean>();
  const [hasWorkflowSecurityWarnings, setHasWorkflowSecurityWarnings] = useState(false);
  const [isCreatingSession, setIsCreatingSession] = useState(false);
  // The identity a NEW chat's composer is addressed by: its TAB. `terminalKey`
  // is the tab id — `ChatGroupsShell`, the one place a BaseChat is mounted,
  // always passes it — and `ChatGroupsProvider` owns the draft's lifetime by the
  // same id. With no tab there is nothing that could release a draft, so none
  // is kept.
  const composerDraftKey = terminalKey ? composerDraftKeyForTab(terminalKey) : undefined;
  const inputDraftKey =
    terminalKey && sessionId
      ? existingChatComposerDraftKey(terminalKey, sessionId)
      : composerDraftKey;
  const [anonymousReasoningDraftKey] = useState(() => crypto.randomUUID());
  const reasoningDraftKey = composerDraftKey ?? anonymousReasoningDraftKey;
  // F3 — the model this chat is about to be created on is the one on screen.
  const confirmNewChatModel = useConfirmNewChatModel();
  // #39 — the working directory chosen in the composer BEFORE a session
  // exists (sidebar "New chat" mounts this chat with no sessionId, so
  // DirSwitcher has nothing to persist to yet). Read exactly once, by the
  // pre-session createSession below; once a session exists DirSwitcher
  // persists directly via updateWorkingDir and this value is never consulted.
  const [pendingWorkingDir, setPendingWorkingDir] = useState<string | null>(null);
  // W2-PRV-6 — the model picked for this chat before it was sent. Held here,
  // shown by the chip as this chat's model, and bound to the chat by the
  // pre-session submit below, right after `/agent/start` creates it. A pick in
  // an unsent chat used to rewrite the model every new chat starts on.
  //
  // T3-SH-2: held under this chat's TAB, not in this component's state, so the
  // pick outlives a tab switch and the trip to the provider catalog ("Use other
  // provider"), whose model step holds the pick under the same tab.
  const [pendingChatModel, setPendingChatModel] = useHeldChatModel(terminalKey);
  const { changeModel, currentProvider, currentModel } = useModelAndProvider();
  // DR-33 (design §4): monitors set before the first message, held under this
  // chat's tab beside the held model, and sent with the start that creates it.
  const [draftDecisions, setDraftDecisions] = useDraftDecisionSettings(terminalKey);
  const publicDecisionConfirm = usePublicDecisionConfirm('send');
  useEffect(() => {
    if (sessionId) {
      setPendingChatModel(null);
      setDraftDecisions(null);
    }
  }, [sessionId, setPendingChatModel, setDraftDecisions]);
  const pendingChatModelScope = useMemo(
    () => (sessionId ? null : { choose: setPendingChatModel, tabId: terminalKey }),
    [sessionId, setPendingChatModel, terminalKey]
  );
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [showEditWorkflowModal, setShowEditWorkflowModal] = useState(false);

  // ---- Terminal dock seam -------------------------------------------------
  // With /pair's shell mounted the terminal is PER CHAT TAB: this chat drives
  // its own terminal through the context, keyed by its tab id (terminalKey), so
  // opening it here never touches another tab's. Everywhere else
  // (/extensions, the Hub) there is no provider, useTerminalDock() returns null,
  // and BaseChat keeps its own local dock exactly as before.
  const terminalDock = useTerminalDock();
  // Falls back to sessionId off /pair, where there is no shell to hand a tab id
  // and the key is only ever compared against itself.
  const terminalDockKey = terminalKey ?? sessionId;
  const [localTerminalDockOpen, setLocalTerminalDockOpen] = useState(false);
  const isTerminalDockOpen = terminalDock
    ? terminalDock.isOpenFor(terminalDockKey)
    : localTerminalDockOpen;
  // sessionWorkingDir is computed far below (it needs `session`), but the setter
  // must be stable and defined here. A ref, assigned at the definition site, is
  // the seam: the dock only ever reads a cwd at the instant it opens.
  const sessionWorkingDirRef = useRef<string | undefined>(undefined);
  const setIsTerminalDockOpen = useCallback(
    (next: boolean) => {
      if (terminalDock) terminalDock.setOpen(terminalDockKey, next, sessionWorkingDirRef.current);
      else setLocalTerminalDockOpen(next);
    },
    [terminalDock, terminalDockKey]
  );
  /**
   * "Run" on a shell code block in this chat's transcript.
   *
   * Open first, then deliver. Opening a terminal that has none creates a pane,
   * so at click time there is nothing to write to — `terminalRunChannel` holds
   * the command for the few commits that takes. Ordering is therefore not
   * load-bearing for correctness, only for honesty: the dock is what the user
   * asked for, the command is what they asked it to do.
   *
   * Reaching the pane through the channel rather than a ref is deliberate; the
   * pty's session id is private to the pane and re-minted on a cwd change, and
   * routing around the pane would also skip the buffer that already absorbs
   * "the shell has not finished starting". Stable, because MarkdownContent and
   * CodeBlock are both memo'd.
   *
   * Returns whether the command is on its way, so the button can say what
   * actually happened. `false` means the pane's shell has exited and the bytes
   * would vanish — the one case where "Sent" would be a lie.
   */
  const handleRunInTerminal = useCallback(
    (command: string): boolean => {
      setIsTerminalDockOpen(true);
      return runInTerminal(terminalDockKey, command);
    },
    [setIsTerminalDockOpen, terminalDockKey]
  );
  // What the transcript is handed: no Run on a shell code block where there is
  // no terminal to run it in (a browser, rq2-088). Stable either way.
  const transcriptRunInTerminal = runInTerminalWhereOffered(handleRunInTerminal);
  const reportedArtifactRenderErrorsRef = useRef<Set<string>>(new Set());
  const pendingArtifactRenderFeedbackRef = useRef<Message | null>(null);
  // Wall-clock of the last moment the agent was actively working. Used to decide
  // whether an artifact render failure belongs to the current exchange (auto-fix
  // it) or surfaced long after the conversation went quiet (leave it alone).
  const lastAgentActiveAtRef = useRef(0);
  const knownArtifactKeysRef = useRef<Set<string>>(new Set());
  const artifactInitialScanDoneRef = useRef(false);
  const composerMotionRef = useRef<HTMLDivElement>(null);
  const pendingComposerRectRef = useRef<ReturnType<HTMLDivElement['getBoundingClientRect']> | null>(
    null
  );

  const isMobile = useIsMobile();

  // The artifact side panel — the ONE surface on which a generated artifact is
  // ever displayed. Geometry, open/close and rung 2's side-or-stacked decision
  // all live in the shared hook, because the saved-session and shared-session
  // views mount the same panel and must behave identically. What stays here is
  // the part that needs a LIVE conversation: auto-open on a fresh artifact, and
  // feeding a render failure back to the agent.
  // The conversation glide needs the panel's "before" rects, so the panel tells
  // it synchronously before an open or a close changes the grid. The handler is
  // defined below, beside the glide; the panel reads this ref at call time.
  const presentedChangeRef = useRef<((change: ArtifactPanelPresentedChange) => void) | null>(null);
  const artifactPanel = useArtifactPanel({
    isMobile,
    allowWindowResize,
    enabled: artifactPanelEnabled,
    onPresentedChange: (change) => presentedChangeRef.current?.(change),
  });
  const {
    splitPaneRef,
    artifact: presentedArtifact,
    openArtifact: handleOpenArtifact,
    reset: resetArtifactPanel,
    previewMode,
    sideWidth: previewSideWidth,
  } = artifactPanel;
  const previewMounted = Boolean(presentedArtifact && artifactPanelEnabled);

  // THE CONVERSATION GLIDE (spec 3.5): when the summary rail or a side preview
  // takes its column, the grid snaps and the transcript cell and composer bar
  // FLIP from where they were (hooks/useColumnGlide.ts).
  const columnGlide = useColumnGlide(splitPaneRef);
  const scrollAnchorRestoreRef = useRef<(() => void) | null>(null);
  presentedChangeRef.current = (change) => {
    // A stacked sheet moves the conversation down, not sideways: nothing to glide.
    if (change.layout !== 'side') return;
    columnGlide.capture({ windowGrowing: change.windowGrowing });
    // Keep the card the person clicked where it was while the column narrows.
    scrollAnchorRestoreRef.current = change.presented
      ? captureScrollAnchor(scrollRef.current?.viewportRef.current, document.activeElement)
      : null;
  };
  const [liveBrowserShare, setLiveBrowserShare] = useState<LiveBrowserShare | null>(null);
  const [filePreviewRevision, setFilePreviewRevision] = useState<string | null>(null);
  // Publishes this panel to the agent. Chat-only: reading a saved transcript's
  // panel would be reading a different conversation's screen.
  useArtifactPanelAccess({
    sessionId,
    artifact: presentedArtifact,
    isOpen: Boolean(presentedArtifact && artifactPanelEnabled),
    liveBrowserShare,
    panelRootRef: splitPaneRef,
    fileSourceRevision: filePreviewRevision,
  });
  const { state: sidebarState } = useSidebar();
  const [isSidebarCompact, setIsSidebarCompact] = useState(() => {
    return typeof window !== 'undefined' && window.innerWidth < SIDEBAR_COMPACT_TITLE_WIDTH;
  });
  const isMacOS = (window?.electron?.platform || 'darwin') === 'darwin';
  const { diverge } = useDiverge();
  const isCompactSidebarOverlayOpen = isSidebarCompact && !isMobile && sidebarState !== 'collapsed';
  const reserveTitlebarControls =
    isMacOS && (isMobile || isSidebarCompact || sidebarState === 'collapsed');
  const sessionPillPaddingLeft = getSessionTitlePadding(
    isCompactSidebarOverlayOpen,
    reserveTitlebarControls
  );
  const setView = useNavigation();

  useEffect(() => {
    const updateSidebarCompact = () => {
      setIsSidebarCompact(window.innerWidth < SIDEBAR_COMPACT_TITLE_WIDTH);
    };

    updateSidebarCompact();
    window.addEventListener('resize', updateSidebarCompact);
    return () => window.removeEventListener('resize', updateSidebarCompact);
  }, []);

  // `px-1`, not `pr-1`: this padding exists to keep the transcript off the
  // scrollbar, but as a right-only inset it made the scroll viewport 4px
  // narrower on ONE side, so the `mx-auto` readable column centred 4px left of
  // true centre. Padding the gutter symmetrically costs 4px of width and buys
  // an actually centred column. Measured in Electron: 198/202 -> 200/200.
  //
  // ⚠ NOTHING VERTICAL BELONGS HERE, and `pb-10` is why the rule is written
  // down. `className` lands on the ScrollArea *Root*, and the Viewport inside
  // it is `h-full` — so a bottom padding here does not put space after the
  // last message, it makes the SCROLL VIEWPORT 40px shorter. Measured: root
  // 646 / viewport 606. That 40px band is empty at every scroll position,
  // cannot be scrolled into, and is invisible to anyone reading the composer's
  // own layout. It was the largest of the three separate boxes that were each
  // declaring part of the distance to the composer (see the composer bar's
  // `pt-7`, which is now the only one).
  //
  // And no top padding for the titlebar either (V2-13). The 44px header band
  // above this root always renders, and it is what clears the titlebar
  // controls (they sit inside it, `top-2`). A `pt-11` here for a compact,
  // collapsed or phone-width sidebar was a second 44px under the band: a dead
  // strip that put the transcript at y=88 beside a rail card at y=56.
  const contentClassName = 'px-1';

  // Use shared file drop
  const { droppedFiles, setDroppedFiles, handleDrop, handleDragOver } = useFileDrop();

  const onStreamFinish = useCallback(() => {}, []);

  const [isCreateWorkflowModalOpen, setIsCreateWorkflowModalOpen] = useState(false);
  const hasAutoSubmittedRef = useRef(false);

  // Reset auto-submit flag when session changes
  useEffect(() => {
    resetArtifactPanel();
    hasAutoSubmittedRef.current = false;
    setDiagnosticsOpen(false);
    setReviewOpen(false);
    // Only the LOCAL dock. The /pair terminal is keyed by tab id in the context,
    // not by session, so an empty tab binding a real session (its only in-place
    // sessionId change) must NOT close the terminal that belongs to the tab.
    setLocalTerminalDockOpen(false);
    setShowEditWorkflowModal(false);
    knownArtifactKeysRef.current.clear();
    artifactInitialScanDoneRef.current = false;
  }, [sessionId, resetArtifactPanel]);

  const {
    session,
    sessionIncarnation,
    messages,
    chatState,
    setChatState,
    handleSubmit,
    retryTurn,
    submitSystemMessage,
    submitElicitationResponse,
    stopStreaming,
    abandonContinuation,
    recoverPendingContinuation,
    steer,
    sessionLoadError,
    turnError,
    stopConfirmed,
    setWorkflowUserParams,
    tokenState,
    turnStartedAt,
    lastMessageAt,
    pendingSteer,
    steerRecoveries,
    pendingContinuation,
    agentReady,
    notifications: toolCallNotifications,
    pendingToolCalls,
    pinnedModel,
    onMessageUpdate,
  } = useChatStream({
    sessionId,
    onStreamFinish,
  });

  // A new chat's first message, from the send until the chat's store holds it:
  // the transcript shows it at once and the rail knows the chat is new (vision
  // V2-R8-2). See summary/useFirstSend.ts.
  const firstSend = useFirstSend({
    sessionId,
    messageCount: messages.length,
    failed: !!turnError || !!sessionLoadError,
  });
  const endFirstSend = firstSend.end;

  // Crew access (ui-redesign-spec, "Revoke"): a chat whose grant was revoked or ran out is refused
  // by the daemon on every turn. Say so above the composer and hold it, instead of letting the next
  // message fail with a model error. Display only — the daemon decides either way. A turn the
  // daemon refuses for the chat's access while it is open moves the bar at once (D-1).
  const crewAccess = useChatCrewAccess(sessionId, { turnError });
  // F1: the hold covers every path that sends without the composer, and each asks BEFORE it
  // changes anything — Edit in place used to truncate the stored chat, then be refused.
  const refuseWhileCrewHeld = useCrewResendHold(crewAccess);
  const heldMessageUpdateAlways = useCallback(
    (messageId: string, newContent: string, editType?: 'diverge' | 'edit') =>
      refuseWhileCrewHeld() ? false : onMessageUpdate(messageId, newContent, editType),
    [onMessageUpdate, refuseWhileCrewHeld]
  );
  const heldRetryTurn = useCallback(() => {
    if (refuseWhileCrewHeld()) return;
    void retryTurn();
  }, [retryTurn, refuseWhileCrewHeld]);
  const heldSteer = useCallback(
    (text: string) => (refuseWhileCrewHeld() ? Promise.resolve(false) : steer(text)),
    [steer, refuseWhileCrewHeld]
  );
  const heldSubmit = useCallback(
    (text: string, attachments?: UserAttachment[]) =>
      refuseWhileCrewHeld() ? Promise.resolve(false) : handleSubmit(text, attachments),
    [handleSubmit, refuseWhileCrewHeld]
  );

  // D4: re-send a steer the daemon stored as unanswered. Stable, so the message
  // list's memoised render is not rebuilt on every render of this component.
  const handleSendAgain = useCallback(
    (text: string) => {
      void heldSubmit(text);
    },
    [heldSubmit]
  );

  // BR-71 §4.5 — the glass-box header on a subagent's tab. Inert (and silent on
  // the wire) for an ordinary session.
  const subagent = useSubagentSession(sessionId);
  // Returns null outside a ChatGroupsProvider (useChatGroups does NOT throw).
  // BaseChat is mounted per tab by ChatGroupsShell, so in practice this is
  // non-null wherever a subagent tab exists; the optional call below is what
  // keeps the standalone mounts (which have no tab strip to open a parent into)
  // from crashing.
  const chatGroups = useChatGroups();
  // Is this a delegated subagent's chat — and if the answer is not in yet, say
  // so rather than saying no. Three sources, and `subagentComposerKind` is
  // where the three-way decision lives (with its own unit tests):
  //
  // - the badge the daemon's workspace frame put on the tab when it opened it
  //   for a subagent it had just spawned — the same annotation the tab strip
  //   draws the robot glyph from, and the only source known at MOUNT;
  // - the chat store's row, which in a browser is the only way a subagent's
  //   chat loads at all (`loadReadOnlySubagentChat`);
  // - the header hook's own read, which is positive-only.
  //
  // ⚠ Neither read is prompt. They are ordinary requests, and in a browser they
  // queue behind every open event stream: the page holds one per observed tab
  // and the browser allows six connections per origin. Measured on 2026-09-11
  // with a subagent running, the store's `/agent/resume` took 4.8 s to be
  // refused and its session read was still pending five seconds later — all of
  // it the running window, which is exactly when the ordinary composer offered
  // a Stop that could only be refused.
  //
  // ⚠ And the badge does NOT close that window on its own, which is what made
  // this a three-state decision rather than a boolean. `tabAnnotations` is
  // ordinary React state written only from live daemon frames; the tab LAYOUT is
  // persisted to `localStorage` per window and the annotations are not. So a
  // reloaded page — or a tab opened from History, which never had a frame —
  // restores the subagent's tab with no badge, both reads start from nothing,
  // and every source reads `false`. A boolean reported that as "not a
  // subagent", and mounted the composer.
  const subagentChatKind = subagentComposerKind({
    badge: chatGroups?.tabAnnotations?.[sessionId]?.badge,
    sessionId,
    loadedSessionId: session?.id,
    loadedSessionType: session?.session_type,
    hookSaysSubagent: subagent.isSubagent,
    loadFailed: sessionLoadError !== undefined,
  });
  // SD-8: in a browser such a chat can only be read (see `subagentReadOnly.ts`),
  // and so can one whose kind is not settled YET — the composer is withheld in
  // both. So everything that keys off "there is a composer to use" keys off the
  // slot's own decision, never off "this is a subagent's chat": the two differ
  // for exactly the window this fix is about.
  const subagentTabReadOnly = composerSlotMode(subagentChatKind) !== 'composer';
  // E-12: a read-only subagent tab cannot save an edit, so it is offered none;
  // `UserMessage` draws its pencil only with this callback. Still the held one
  // everywhere else (F1, `crewResendHold.test.tsx`).
  const heldMessageUpdate = subagentTabReadOnly ? undefined : heldMessageUpdateAlways;

  const canDivergeSession = useMemo(
    () => messages.some((message) => message.role === 'assistant'),
    [messages]
  );

  // #44 — authoritative working-dir lock for the folder chip. Derived from the
  // last-fetched session metadata (not the loaded transcript's length, which is
  // 0 while a resumed transcript hydrates and >0 after a failed optimistic
  // first submit). See deriveWorkingDirLocked for the full rationale.
  const workingDirLocked = deriveWorkingDirLocked({
    sessionId,
    persistedMessageCount: session ? (session.message_count ?? 0) : undefined,
    hasAssistantMessage: canDivergeSession,
    chatState,
  });
  const handleTitleDiverge = useCallback(async () => {
    if (!canDivergeSession) return;
    await diverge(sessionId);
  }, [canDivergeSession, diverge, sessionId]);

  const submitArtifactRepairMessage = useCallback(
    (message: Message): boolean => {
      // A chat held for its Crew access starts no turn of its own accord (F1).
      if (refuseWhileCrewHeld({ quiet: true })) return false;
      if (!shouldAutoRepairArtifact(chatState, lastAgentActiveAtRef.current, Date.now())) {
        // Conversation is over — do not auto-resume it to repair a failure the
        // user almost certainly caused by editing or deleting the artifact.
        return false;
      }

      if (chatState === ChatState.Idle) {
        // A turn just wrapped up (grace window): fold the fix in now.
        pendingArtifactRenderFeedbackRef.current = null;
        void submitSystemMessage(message);
      } else {
        // A turn is still running: queue the fix so it lands when the turn ends
        // instead of interrupting it mid-flight.
        pendingArtifactRenderFeedbackRef.current = message;
      }
      return true;
    },
    [chatState, submitSystemMessage, refuseWhileCrewHeld]
  );

  const handleArtifactRenderError = useCallback(
    (error: ArtifactRenderError) => {
      const key = `${error.artifactTitle}\n${error.message}\n${error.detail ?? ''}`;
      if (reportedArtifactRenderErrorsRef.current.has(key)) return;

      // Only mark the failure as handled if we actually acted on it. Otherwise a
      // failure seen while the chat is dormant would block the agent from fixing
      // the same artifact if it re-renders during a later, active turn.
      if (submitArtifactRepairMessage(createArtifactRenderRepairMessage(error))) {
        reportedArtifactRenderErrorsRef.current.add(key);
      }
    },
    [submitArtifactRepairMessage]
  );

  // Stamp the last-active time whenever the agent is working, so the grace window
  // above measures from the end of real activity (not from session load).
  useEffect(() => {
    if (chatState !== ChatState.Idle && chatState !== ChatState.LoadingConversation) {
      lastAgentActiveAtRef.current = Date.now();
    }
  }, [chatState]);

  useEffect(() => {
    if (chatState !== ChatState.Idle || !pendingArtifactRenderFeedbackRef.current) return;
    const message = pendingArtifactRenderFeedbackRef.current;
    pendingArtifactRenderFeedbackRef.current = null;
    if (refuseWhileCrewHeld({ quiet: true })) return;
    void submitSystemMessage(message);
  }, [chatState, submitSystemMessage, refuseWhileCrewHeld]);

  const stageComposerMotion = useCallback(() => {
    const rect = composerMotionRef.current?.getBoundingClientRect();
    if (rect) {
      pendingComposerRectRef.current = rect;
    }
  }, []);

  // Generate command history from user messages (most recent first)
  const commandHistory = useMemo(() => {
    return messages
      .reduce<string[]>((history, message) => {
        if (message.role === 'user' && message.metadata?.userVisible !== false) {
          const text = getTextContent(message).trim();
          if (text) {
            history.push(text);
          }
        }
        return history;
      }, [])
      .reverse();
  }, [messages]);

  useEffect(() => {
    hasAutoSubmittedRef.current = runInitialMessageAutoSubmit({
      hasSession: Boolean(session),
      hasAutoSubmitted: hasAutoSubmittedRef.current,
      initialMessage,
      initialAttachments,
      shouldStartAgent: searchParams.get('shouldStartAgent') === 'true',
      submit: heldSubmit,
      clearRouterState: () =>
        navigate(location.pathname + location.search, {
          replace: true,
          state: { ...location.state, initialMessage: undefined, initialAttachments: undefined },
        }),
      onConsumed: onInitialMessageConsumed,
      // The composer never held this text, so a refusal has nothing to repair
      // from. Give the message back through the composer instead of dropping it,
      // and out of the transcript, where the first send had put it (V2-R8-2).
      onRefused: (message, attachments) => {
        endFirstSend();
        returnInitialMessageToComposer({ sessionId, message, attachments });
      },
    });
  }, [
    session,
    sessionId,
    initialMessage,
    initialAttachments,
    searchParams,
    heldSubmit,
    navigate,
    location,
    onInitialMessageConsumed,
    endFirstSend,
  ]);

  // Resolve session-scoped vision capability whenever the session's bound
  // provider or model changes. Falls back to null (== use global context) if
  // either piece isn't loaded yet.
  React.useEffect(() => {
    const sessionProvider = session?.provider_name;
    const sessionModel = session?.model_config?.model_name;
    if (!sessionProvider || !sessionModel) {
      setSessionSupportsVision(null);
      setSessionSupportedInputMimeTypes(undefined);
      return;
    }
    let cancelled = false;
    setSessionSupportsVision(false);
    setSessionSupportedInputMimeTypes(null);
    (async () => {
      try {
        const metadata = await getProviderMetadata(sessionProvider, getProviders);
        if (!cancelled) {
          setSessionSupportsVision(modelSupportsVision(metadata, sessionModel));
          setSessionSupportedInputMimeTypes(modelSupportedInputMimeTypes(metadata, sessionModel));
        }
      } catch {
        if (!cancelled) {
          setSessionSupportsVision(false);
          setSessionSupportedInputMimeTypes(null);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [session?.provider_name, session?.model_config?.model_name, getProviders]);

  /**
   * Resolves FALSE when the message was not taken and the composer must hand it
   * back (ChatInput does, through this tab's draft). The pre-session branch
   * resolves TRUE only when the chat was created — the message then travels to
   * it as cargo — and FALSE both when F3's model check refused before anything
   * was attempted (silently: that toast is F3's own) and when `createSession`
   * failed (`handleCreateSessionError` has said so). There is exactly one
   * give-back either way: the composer's.
   */
  const handleFormSubmit = async (e: React.FormEvent): Promise<boolean> => {
    const customEvent = e as unknown as CustomEvent;
    const textValue = customEvent.detail?.value || '';
    const attachments = customEvent.detail?.attachments ?? [];
    if (textValue.trim() || (Array.isArray(attachments) && attachments.length > 0)) {
      stageComposerMotion();
    }

    // If no session exists, create one and navigate with the initial message
    const hasAttachments = Array.isArray(attachments) && attachments.length > 0;
    if (!session && !sessionId && (textValue.trim() || hasAttachments) && !isCreatingSession) {
      const effortScope = draftReasoningScope(reasoningDraftKey);
      const submittedEffort = getReasoningEffort(effortScope);
      // W2-PRV-6 — a model picked for this chat before it was sent. The chip
      // names it, so it (not the app-wide selection) is what this chat runs on.
      const chosenModel = pendingChatModel;
      // F3. `/agent/start` binds whatever the app-wide selection is NOW, and the
      // composer's chip is this window's copy of it. A refusal here has already
      // put the fresh model on screen; resolving `false` hands the text back.
      // Not asked when this chat has a model of its own: the chip names that
      // one, and it is bound below before anything is sent.
      if (!chosenModel && !(await confirmNewChatModel())) return false;
      // T3-SH-1: a public held model is disclosed BEFORE its chat is created
      // (`/agent/start`), let alone sent to. While the disclosure is due, the
      // dialog is up (the gate below keys on the held pick) and the message is
      // handed back.
      if (!(await heldModelMayBeSent(chosenModel, getProviders))) return false;
      setIsCreatingSession(true);
      // The message is in the transcript from this commit on (V2-R8-2).
      firstSend.begin(textValue);
      try {
        // #39 — honour the directory picked in the composer before the
        // session existed; default only when none was chosen.
        const newSession = await createSession(
          resolveNewSessionWorkingDir(pendingWorkingDir, getInitialWorkingDir()),
          {
            allExtensions: extensionsList,
            ...draftDecisionStartOptions(draftDecisions, chosenModel, {
              provider: currentProvider,
              model: currentModel,
            }),
            confirmPublicDecisionModels: publicDecisionConfirm.confirm,
          }
        );
        firstSend.created(newSession.id);
        // The chat's own model, through the same per-chat bind a started chat's
        // switch uses (user proof included), BEFORE the first message goes
        // anywhere. A refused or failed bind sends nothing: the message would
        // otherwise reach a model the person did not choose. `changeModel` has
        // already said why; `false` hands the text back.
        if (!(await bindHeldChatModel(newSession.id, chosenModel, changeModel))) {
          setIsCreatingSession(false);
          firstSend.end();
          return false;
        }
        adoptDraftReasoningEffort(effortScope, newSession.id, submittedEffort);
        customEvent.detail?.onAcceptedSession?.(newSession.id);
        navigateToRoute(
          navigate,
          `/pair?resumeSessionId=${newSession.id}`,
          {
            resumeSessionId: newSession.id,
            initialMessage: textValue,
            initialAttachments: attachments,
            // The chat binds to the tab its message was typed in — never to
            // whichever blank tab happens to be focused when the start answers,
            // which could be another tab holding its own unsent message
            // (`OpenTabPayload.originTabId`).
            originTabId: terminalKey,
          },
          { replace: true }
        );
        return true;
      } catch (err) {
        setIsCreatingSession(false);
        firstSend.end();
        // `false`: the composer hands the message back to this tab's draft.
        return handleCreateSessionError(err);
      }
    }

    if (workflow && textValue.trim()) {
      setHasStartedUsingWorkflow(true);
    }
    // The composer holds itself; a queued message, a compact and a steer that fell back to a send
    // arrive here instead, and are handed back rather than refused by the daemon (F1).
    return submitAndReturnToBottom({ sessionId, submit: heldSubmit }, textValue, attachments);
  };

  // `tokenState` is what moves in a live chat: `session` is the row the chat was
  // opened with, so keyed on it alone the ledger, and the footer's cost and By
  // model list, stayed as they were on open until a reload. `turnRunning` lets
  // it read the ledger again after a turn ends, for side calls billed later (a
  // background compaction), which move no counter.
  const {
    sessionCosts,
    modelRows,
    ledgerSettled,
    reload: reloadCost,
  } = useCostTracking({
    session,
    liveTokens: tokenState,
    turnRunning: isRunningState(chatState),
  });
  // The footer prices this chat's ledger, or its counters when the ledger has no
  // rows; never the counters while the ledger is still to answer, or the cost
  // it shows is withdrawn a moment later (vision V2-R5-5).
  const footerCost = footerCostInputs({
    ready: !!session && ledgerSettled,
    tokenState,
    session,
    sessionCosts,
    modelRows,
  });
  // A stored usage limit notice that lands asks the composer to read the chat's limit again.
  const usageLimitNoticeKey = useMemo(() => latestUsageLimitNoticeKey(messages), [messages]);

  // While a chat's transcript loads there is no `session`, and the chat looked
  // new: no rail, the empty composer's placeholder, the new-chat model on the
  // chip and an empty context ring (vision V2-R5-6). Its row, from the listing
  // or a read of the row alone, says what the load will say. Loading counts
  // from the commit before the store starts the load, and until the row has
  // answered the column paints nothing rather than a guess (`pending`; round 7,
  // the first open after a reload). See summary/useLoadingChat.ts.
  const loadingChat = useLoadingChat({
    sessionId,
    session,
    hasLoadError: !!sessionLoadError,
    chatState,
    messageCount: messages.length,
    creatingChat: isCreatingSession,
    startingWithCargo: !!initialMessage || (initialAttachments?.length ?? 0) > 0,
  });
  const chatLoading = loadingChat.loading;
  const loadingChatRow = loadingChat.row;
  const loadingChatKnownMessages = loadingChat.knownMessages;
  const chatPending = loadingChat.look === 'pending';
  // What the column holds (the composer and the subagent line) is painted only
  // once the chat's look is known. Opacity alone: the composer keeps the focus
  // it takes on mount and stays reachable by keyboard and screen reader.
  const chatPendingStyle: React.CSSProperties | undefined = chatPending
    ? { opacity: 0, pointerEvents: 'none' }
    : undefined;

  const workflow = session?.workflow;

  useEffect(() => {
    if (!workflow) return;

    // Only prompt to trust a workflow when it is about to run for the FIRST
    // time — not when merely opening/browsing a scheduled-job's past
    // conversation. Scheduled-job sessions always carry a `workflow` and, once
    // they have run, have a non-zero message_count; re-popping the click-eating
    // "Trust and Execute" modal over a completed transcript is what made viewing
    // that history feel like the whole app had frozen. A resumed conversation
    // has already executed, so treat it as accepted for viewing.
    if ((session?.message_count ?? 0) > 0) {
      setHasNotAcceptedWorkflow(false);
      return;
    }

    (async () => {
      const accepted = await window.electron.hasAcceptedWorkflowBefore(workflow);
      setHasNotAcceptedWorkflow(!accepted);

      if (!accepted) {
        const scanResult = await scanWorkflow(workflow);
        setHasWorkflowSecurityWarnings(scanResult.has_security_warnings);
      }
    })();
  }, [workflow, session?.message_count]);

  const handleWorkflowAccept = async (accept: boolean) => {
    if (workflow && accept) {
      await window.electron.recordWorkflowHash(workflow);
      setHasNotAcceptedWorkflow(false);
    } else {
      setView('chat');
    }
  };

  // Gated on agentReady: tools do not exist until the extensions do, and this
  // hook has no other reason to refetch.
  const toolCount = useToolCount(sessionId, agentReady);
  const sessionWorkingDir = session && session.id === sessionId ? session.working_dir : undefined;
  const artifactRefreshRevision = useArtifactLiveRefresh(
    sessionId,
    messages,
    presentedArtifact,
    sessionWorkingDir,
    session?.id === sessionId
  );
  // Feed the terminal-dock seam declared at the top of this component. Assigned
  // on every render; only ever READ at the instant the dock opens.
  sessionWorkingDirRef.current = sessionWorkingDir;
  // The working dir anchors relative paths a tool call names (`results/plot.png`).
  const streamingTextMessageIndex =
    chatState !== ChatState.Idle &&
    chatState !== ChatState.LoadingConversation &&
    messages[messages.length - 1]?.role === 'assistant'
      ? messages.length - 1
      : undefined;
  // Existence-gated, the way chat links already are (`MarkdownContent` ->
  // `useFileLinkExistence`): a path the assistant only NAMED is not a card until
  // the main process confirms it is really there.
  const { artifacts: sessionArtifacts, gatePending } = useSessionArtifacts(
    messages,
    sessionWorkingDir,
    streamingTextMessageIndex
  );
  const sessionToolCallCount = useMemo(() => countSessionToolCalls(messages), [messages]);
  const codeDelta = useMemo(() => collectCodeDelta(messages), [messages]);
  // The per-model ledger can supersede live counters only when every row has a
  // certified billed total; incomplete historical rows stay visibly unknown.
  const totalSessionTokens = mostCompleteBilledTokens(
    selectBilledTokens(tokenState, session),
    modelRows
  );

  useEffect(() => {
    if (!session) return;
    const suppressedKeys = new Set(
      sessionArtifacts
        .filter(
          (artifact) =>
            keepCurrentLiveAppPreview(presentedArtifact, artifact) ||
            shouldPreserveOfficePreview(presentedArtifact, artifact)
        )
        .map(artifactKey)
    );
    const decision = decideArtifactAutoOpen({
      scanDone: artifactInitialScanDoneRef.current,
      knownKeys: knownArtifactKeysRef.current,
      reportedMessageCount: session.message_count ?? 0,
      loadedMessageCount: messages.length,
      artifactKeys: sessionArtifacts.map(artifactKey),
      gatePending,
      suppressedKeys,
    });
    switch (decision.action) {
      case 'wait':
        return;
      case 'snapshot':
        knownArtifactKeysRef.current = decision.knownKeys;
        artifactInitialScanDoneRef.current = true;
        return;
      case 'none':
        return;
      case 'bank':
        knownArtifactKeysRef.current = decision.knownKeys;
        return;
      case 'open':
        knownArtifactKeysRef.current = decision.knownKeys;
        handleOpenArtifact(sessionArtifacts[decision.openIndex]);
        return;
    }
  }, [
    gatePending,
    handleOpenArtifact,
    messages.length,
    presentedArtifact,
    session,
    sessionArtifacts,
  ]);

  // Listen for scroll-to-bottom requests (e.g. from MCP UI prompt actions).
  // Dispatched by MCPUIResourceRenderer, which renders INSIDE a chat — so
  // match by sessionId, or an artifact in chat A scrolls chat B.
  useEffect(() => {
    const handleGlobalScrollRequest = createScrollToBottomHandler({
      sessionId,
      scrollToBottom: () => scrollRef.current?.scrollToBottom?.(),
    });

    window.addEventListener('scroll-chat-to-bottom', handleGlobalScrollRequest);
    return () => window.removeEventListener('scroll-chat-to-bottom', handleGlobalScrollRequest);
  }, [sessionId]);

  // Match on the ORIGIN session, not detail.newSessionId. Diverging creates a
  // brand-new session, so newSessionId belongs to no mounted BaseChat — filtering
  // on it would match nobody. detail.sessionId is the session the user actually
  // diverged FROM (ChatStreamController.sessionId, chatStreamStore.tsx), i.e. the
  // one chat that should navigate. Without this every mounted BaseChat fires its
  // own navigate() to the same URL: N racing navigations.
  useEffect(() => {
    const handleSessionDiverged = createSessionDivergedHandler({ sessionId, navigate });

    window.addEventListener('session-diverged', handleSessionDiverged);

    return () => {
      window.removeEventListener('session-diverged', handleSessionDiverged);
    };
  }, [location.pathname, navigate, sessionId]);

  const handleWorkflowCreated = (workflow: Workflow) => {
    toastSuccess({
      title: 'Workflow created',
      msg: `"${workflow.title}" has been saved and is ready to use.`,
    });
  };

  const chat: ChatType = {
    messages,
    workflow,
    sessionId,
    name: session?.name || 'New chat',
  };

  useMirrorFocusedChat({
    focused: isFocusedChatPane(chatGroups, terminalKey, sessionId),
    sessionId,
    sessionName: session?.name,
    messages,
    workflow,
    setChat,
  });

  // Keep the latest onSessionUpdate in a ref so changes to its identity (e.g., a
  // new arrow on every render) don't refire this effect. The effect must fire
  // only when the session id/name actually changes — otherwise we'd loop through
  // setState in parent, re-render this child, get a new callback identity, fire
  // again, ad infinitum.
  const onSessionUpdateRef = useRef(onSessionUpdate);
  useEffect(() => {
    onSessionUpdateRef.current = onSessionUpdate;
  }, [onSessionUpdate]);
  const sessionUpdateId = session?.id;
  const sessionUpdateName = session?.name;
  const sessionUpdateUserSetName = session?.user_set_name;
  // The session's directory rides along so the tab can record it. `ChatTab.cwd`
  // had no writer, so a torn-off window fell back to `os.homedir()` and every
  // new chat opened there was created in `~` rather than the project. It is in
  // the dependency list as well as the body, so a later `update_working_dir`
  // reaches the tab instead of leaving it on the directory it was born in.
  const sessionUpdateWorkingDir = session?.working_dir;
  useEffect(() => {
    if (!sessionUpdateId || sessionUpdateName === undefined) return;
    onSessionUpdateRef.current?.({
      id: sessionUpdateId,
      name: sessionUpdateName,
      userSetName: sessionUpdateUserSetName ?? false,
      workingDir: sessionUpdateWorkingDir,
    });
  }, [sessionUpdateId, sessionUpdateName, sessionUpdateUserSetName, sessionUpdateWorkingDir]);

  const handleRename = async (newName: string) => {
    if (onRenameSession) {
      onRenameSession(newName);
      return;
    }
    if (!sessionId) return;
    // One rename path for the title pill, the sidebar row and History:
    // optimistic announce, save with the user proof, roll back with the
    // daemon's sentence on a refusal (utils/sessionNameSync.ts).
    await renameSessionOptimistically(
      sessionId,
      newName,
      session ? { name: session.name, userSetName: session.user_set_name ?? false } : null
    );
  };

  const handleOpenTerminal = () => {
    setIsTerminalDockOpen(!isTerminalDockOpen);
  };

  const handleWorkflowReviewAction = () => {
    setReviewOpen(false);
    if (workflow) {
      setShowEditWorkflowModal(true);
    } else {
      setIsCreateWorkflowModalOpen(true);
    }
  };

  const handleDiagnosticsReviewAction = () => {
    setReviewOpen(false);
    setDiagnosticsOpen(true);
  };

  // Only use initialMessage for the prompt if it hasn't been submitted yet
  // If we have a workflow prompt and user workflow values, substitute parameters
  let workflowPrompt = '';
  if (messages.length === 0 && workflow?.prompt) {
    workflowPrompt = session?.user_workflow_values
      ? substituteParameters(workflow.prompt, session.user_workflow_values)
      : workflow.prompt;
  }

  const initialPrompt = workflowPrompt;
  // `!chatLoading`: the commit before a named chat's load starts is `Idle` with
  // nothing in it, and is not the empty state either (round 7).
  const isCleanConversation =
    !suppressEmptyState &&
    messages.length === 0 &&
    !workflow &&
    !initialPrompt &&
    chatState === ChatState.Idle &&
    !chatLoading &&
    !isCreatingSession;

  // The newest line stays against the composer when the transcript changes
  // size while the reader follows it: the subagent's line mounting above it, a
  // shorter or narrower window (vision V2-R6-1). A reader who scrolled up keeps
  // their place. See summary/useTranscriptFollow.ts.
  const transcriptFollow = useTranscriptFollow({
    scrollRef,
    isPreviewStacked: artifactPanel.isStacked,
    transcriptMounted: !isCleanConversation && !sessionLoadError,
  });
  usePermissionRequestReveal({
    sessionId,
    messages,
    chatState,
    transcriptMounted: !isCleanConversation && !sessionLoadError,
    scrollRef,
  });

  // When the list settles: back to the end while the reader follows it (the
  // first settle lands at once), and nowhere once they have scrolled up, the
  // first settle included: a long chat opens at its end, and a reader who
  // scrolled up while its older batches loaded keeps their rows. Nor while a
  // late row is held below the fold (below).
  const handleRenderingComplete = useTranscriptSettle(
    scrollRef,
    messages.length,
    transcriptFollow.isHolding
  );

  // The turn error drawn at the end of the transcript, when the transcript
  // does not already show it as a stored notice. When it does, the failure
  // draws once, as that stored row, and the live row's Retry moves onto it.
  const turnErrorPlacement = useMemo(
    () => placeTurnError(turnError, messages),
    [turnError, messages]
  );
  const turnErrorRow = turnErrorPlacement.row;
  const retryOnNoticeId = turnErrorPlacement.retryOnNoticeId;
  const storedTurnErrorRetry = useMemo(
    () => (retryOnNoticeId ? { messageId: retryOnNoticeId, onRetry: heldRetryTurn } : null),
    [retryOnNoticeId, heldRetryTurn]
  );

  // A chat whose model could not be restored learns it from the agent load,
  // seconds after a long transcript is drawn; that row goes below the fold
  // instead of moving every card on screen up under the pointer (vision
  // V2-R9-2). See summary/useLateRowHold.ts.
  useLateRowHold({
    sessionId,
    transcriptShown: !isCleanConversation && !sessionLoadError && messages.length > 0,
    row: turnErrorRow,
    turnRunning: isRunningState(chatState),
    follow: transcriptFollow,
  });

  // The composer's own FLIP: from the centred empty state to its place above
  // the transcript, on the first turn. Translate only (a `scaleX` squeezed its
  // text) and on the motion tokens. Declared BEFORE the summary rail on purpose:
  // when both move on one commit, the rail's glide finds the composer already
  // moving and leaves it to this animation, whose end rect includes the rail.
  useLayoutEffect(() => {
    if (isCleanConversation) return;

    const from = pendingComposerRectRef.current;
    const element = composerMotionRef.current;
    pendingComposerRectRef.current = null;

    if (!from || !element || typeof element.animate !== 'function') return;
    if (prefersReducedMotion() || isWindowResizing()) return;

    const to = element.getBoundingClientRect();
    const deltaX = from.left - to.left;
    const deltaY = from.top - to.top;
    if (Math.abs(deltaX) < 1 && Math.abs(deltaY) < 1) return;

    const animation = element.animate(
      [
        { transform: `translate3d(${deltaX}px, ${deltaY}px, 0)` },
        { transform: 'translate3d(0, 0, 0)' },
      ],
      { duration: DUR.med, easing: EASE_OUT }
    );

    return () => animation.cancel();
  }, [isCleanConversation]);

  // RUNG 0: THE DOCKED CHAT SUMMARY (spec 3.5). Once a chat has had a turn its
  // summary docks beside the conversation when the pane can seat both at the
  // full 760px measure (Layout/yieldLadder.ts, summaryRailFit); otherwise the
  // header button opens the same content as a popover. Never beside a stacked
  // preview. The rail is a grid column, so the transcript and the composer move
  // together, and its column glides rather than tweening its width.
  //
  // `isCleanConversation` alone would also count the loading screen and a
  // workflow's parameter form, then drop the rail when the chat turns out empty.
  // A new chat's first turn counts from the commit that starts creating it, the
  // one in which the composer's FLIP above leaves the empty state: the rail is
  // then already in the grid when the FLIP measures its target, so the composer
  // moves once and only the transcript glides (V2-08). A chat whose transcript
  // is loading keeps the rail when its row says it has messages, so the column
  // does not re-centre for the load and come back (V2-R5-6).
  const summaryRailChatState = summaryRailChat({
    clean: isCleanConversation,
    messageCount: messages.length,
    loading: chatLoading,
    running: isRunningState(chatState),
    creatingChat: isCreatingSession,
    knownToHaveMessages: loadingChatKnownMessages > 0,
  });
  const summaryActive = summaryRailChatState.active;
  const summaryRail = useSummaryRail({
    splitPaneRef,
    active: summaryActive,
    // A reload, a tab opened from History or a cached transcript also turns the
    // chat active; only a turn that starts here enters the rail.
    chatPhase: summaryRailChatState.chatPhase,
    isMobile,
    previewMode: previewMounted ? previewMode : null,
    previewWidth: previewSideWidth,
    onGlide: (dx, cause) =>
      columnGlide.glideBy(dx, { duration: cause === 'open' ? DUR.med : DUR.fastMax }),
  });
  const summaryRailId = React.useId();

  // The to-do list stays live while someone can see it (the popover or the
  // rail) and while a turn runs, so the header button's progress dot is current
  // even when the rail is folded away. Called here, below the rail, because
  // `summaryActive` needs `isCleanConversation`; still above the early return.
  // Not while the transcript loads: the row read then would only be read again
  // when the session lands.
  const sessionTodos = useSessionTodos(
    sessionId,
    session,
    messages,
    !chatLoading &&
      (reviewOpen || summaryRail.shown || (summaryActive && isRunningState(chatState)))
  );

  // The chat's subagents and its phase plan, on the to-do list's gate (shown,
  // or a turn running), plus one of their own: the roster keeps polling while a
  // background child runs, so it stays current after the turn that started it
  // ended. A row opens its child as a tab and makes it the active one.
  const sessionSubagents = useSessionSubagents(sessionId, messages, {
    visible: !chatLoading && (reviewOpen || summaryRail.shown),
    turnRunning: !chatLoading && summaryActive && isRunningState(chatState),
  });
  // The chat's decision-model activity, aggregated per source (never one row
  // per call), on the same gate as the roster: shown, or a turn running. While
  // a turn runs it polls the settings (other writers change them), and the
  // summary too in a chat with monitors or decision calls.
  const sessionDecisions = useSessionDecisions(sessionId, messages, {
    visible: !chatLoading && (reviewOpen || summaryRail.shown),
    turnRunning: !chatLoading && summaryActive && isRunningState(chatState),
  });
  const [monitorsOpen, setMonitorsOpen] = useState(false);
  // DR-33: why this chat is public when a decision model made it so, read again
  // whenever its decision settings move (the daemon computes it; nothing here folds).
  const privacyBasis = usePrivacyBasis(
    sessionId,
    session?.privacy_tier,
    sessionDecisions.data?.settings ?? null
  );
  const openDecisionHistory = useCallback(
    (filter: DecisionHistoryFilter) => {
      // The popover belongs to the chat; the history opens beside it.
      setReviewOpen(false);
      void handleOpenArtifact(decisionHistoryArtifact(sessionId, filter));
    },
    [handleOpenArtifact, sessionId]
  );
  const openMonitors = useCallback(() => {
    setReviewOpen(false);
    setMonitorsOpen(true);
  }, []);
  // A phase's gate dialog: the person's controls over the gate (pass, skip,
  // retry, edit, remove) and, inside it, the gate's decision history. A phase
  // with no gate opens it on its editor ("Add gate"). Mounted here, beside the
  // Monitors dialog, for the same reason: the summary's popover form unmounts
  // when it closes.
  const [gatePhaseId, setGatePhaseId] = useState<string | null>(null);
  const openPhaseGate = useCallback((phaseId: string) => {
    setReviewOpen(false);
    setGatePhaseId(phaseId);
  }, []);
  const gatePhase = useMemo(
    () => sessionSubagents.data?.plan?.phases.find((phase) => phase.id === gatePhaseId) ?? null,
    [sessionSubagents.data, gatePhaseId]
  );
  // With each phase's status, so a gate row can tell a pass that closed its
  // phase from one that stands until the phase's subagents finish.
  const decisionGates = useMemo<(DecisionGateSource & { status: PhaseStatus })[]>(
    () =>
      (sessionSubagents.data?.plan?.phases ?? []).flatMap((phase) =>
        phase.gate
          ? [{ phaseId: phase.id, title: phase.title, gate: phase.gate, status: phase.status }]
          : []
      ),
    [sessionSubagents.data]
  );
  const firedMonitors = useMemo(() => firedMonitorIds(messages), [messages]);
  const chatGroupsDispatch = chatGroups?.dispatch;
  const openSubagent = useCallback(
    (childSessionId: string, title?: string) => {
      // The popover belongs to this tab; it is not left open behind the child's.
      setReviewOpen(false);
      openSubagentTab(
        { dispatch: chatGroupsDispatch, pathname: location.pathname, navigate },
        childSessionId,
        title
      );
    },
    [chatGroupsDispatch, location.pathname, navigate]
  );

  // The window widened under an open popover: the button is the rail's now, in
  // rail mode it never opens a popover, so a stale one closes.
  useEffect(() => {
    if (summaryRail.shown || summaryRail.mode === 'rail') setReviewOpen(false);
  }, [summaryRail.shown, summaryRail.mode]);

  // A preview open or close captured where the conversation was (the panel's
  // `onPresentedChange`, above); play the glide against the layout that has
  // just committed, then put the card the person clicked back in view.
  useLayoutEffect(() => {
    columnGlide.playCaptured({ duration: previewMounted ? DUR.med : DUR.fastMax });
    const restore = scrollAnchorRestoreRef.current;
    scrollAnchorRestoreRef.current = null;
    if (restore) {
      // The clicked card's place wins over the end for this one width change.
      transcriptFollow.keepPlaceForWidthChange();
      restore();
    }
  }, [previewMounted, columnGlide, transcriptFollow]);

  /**
   * Issue #56 / F2 — what THIS chat runs on, when the app-wide selection
   * provably cannot. `restore_provider_from_session` binds the session row's own
   * provider, so the composer's model chip and context gauge were naming a model
   * that never served the turn and sizing the gauge to its window.
   *
   * Free: both facts already ride the `/agent/resume` payload the chat stream
   * holds. See `privacy/usePinnedModel.ts` for the one rule, and for why the
   * override is gated rather than unconditional.
   *
   * While the transcript loads, the same rule reads the chat's row instead
   * (`loadingChatRow`): the chip named the model for NEW chats, padlock and
   * all, on a public chat bound to another model for as long as the load took
   * (vision V2-R5-6), and the ring measured against that model's window.
   */
  const { effectiveModel } = usePinnedModel(session ?? loadingChatRow, pinnedModel);

  // A decision chat (B-3): its model reads the chat and answers, calls no tools
  // and writes no files, so the summary offers neither those figures nor Make
  // workflow nor Monitors. The same predicate the composer hides `+` with.
  const decisionChat = isDecisionProvider(effectiveModel?.provider ?? session?.provider_name);

  // A figure the chat does not know yet is an empty value, never a stand-in the
  // load then replaces (`summaryFigures`: V2-R5-5, V2-R5-6, and a new chat's
  // first send, V2-R8-2). The to-do list counts as still loading too, so its
  // rows arrive at rest with the transcript.
  const summaryProps = {
    ...summaryFigures({
      loading: chatLoading,
      newChat: firstSend.creating,
      hasSession: !!session,
      ledgerSettled,
      billed: totalSessionTokens,
      toolCalls: sessionToolCallCount,
      artifacts: sessionArtifacts.length,
      codeDelta,
    }),
    todos: chatLoading ? { ...sessionTodos, loading: true } : sessionTodos,
    subagents: {
      ...sessionSubagents,
      sessionId,
      onOpen: openSubagent,
      onOpenGate: openPhaseGate,
    },
    decisions: {
      ...sessionDecisions,
      sessionId,
      onOpenHistory: openDecisionHistory,
      onOpenMonitors: openMonitors,
      gates: decisionGates,
      fired: firedMonitors,
    },
    hasWorkflow: !!(workflow ?? loadingChatRow?.workflow),
    // This chat's model and tier, as the model chip and the composer name them.
    chatModel:
      (effectiveModel?.model ?? currentModel)
        ? modelDisplayName((effectiveModel?.model ?? currentModel)!)
        : null,
    privacyTier: session?.privacy_tier ?? loadingChatRow?.privacy_tier ?? null,
    decisionChat,
    subagentChat: subagent.isSubagent,
    onWorkflow: handleWorkflowReviewAction,
    onDiagnostics: handleDiagnosticsReviewAction,
  };

  // A 6px accent dot on the button while the rail is folded away and a step is
  // running, so the live list is never out of mind. Its count is in the name.
  const summaryProgress =
    !summaryRail.shown &&
    isRunningState(chatState) &&
    sessionTodos.items.some((item) => item.status === 'in_progress')
      ? {
          done: sessionTodos.items.filter((item) => item.status === 'completed').length,
          total: sessionTodos.items.length,
        }
      : null;
  // The same dot, and a count in the button's name, while subagents run with
  // the rail folded away.
  const summaryRunningSubagents = summaryRail.shown
    ? 0
    : (sessionSubagents.data?.subagents.filter((row) => isActiveStatus(row.status)).length ?? 0);

  const renderSessionHeaderActions = () => (
    <div
      className="ml-auto flex flex-shrink-0 items-center gap-1"
      style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
    >
      <InAppTerminalHeaderButton open={isTerminalDockOpen} onToggle={handleOpenTerminal} />

      {/* ONE button, two modes (spec 3.5): it shows and hides the docked
          rail where the rail fits, and opens the same content as a popover
          where it does not. */}
      <SummaryHeaderButton
        mode={summaryRail.mode}
        railShown={summaryRail.shown}
        railRendered={summaryRail.rendered}
        railId={summaryRailId}
        railStill={summaryRail.still}
        onToggleRail={summaryRail.toggle}
        popoverOpen={reviewOpen}
        onPopoverOpenChange={setReviewOpen}
        progress={summaryProgress}
        runningSubagents={summaryRunningSubagents}
        summary={summaryProps}
      />
    </div>
  );

  // The message list, held as ONE element across the commits that do not change
  // it (V2-17). No message component is memoised and the list re-renders every
  // row on each render it gets, so toggling the summary rail, opening or closing
  // a preview, or the rail's own exit re-rendered a whole long transcript before
  // the grid could snap and the glide start (200 to 250ms on an 8.5k px chat).
  // React skips an element it has already rendered, so on those commits only
  // the grid, the rail and the glide re-render. Every prop the list reads is a
  // dependency here; the callbacks are stable, and a streamed chunk still
  // rebuilds it through `messages`.
  //
  // `handleOpenArtifact` is the one callback that is NOT stable: the panel
  // rebuilds it whenever the presented artifact changes, which is exactly the
  // preview opening or closing. The list gets a wrapper that reads the latest
  // one at click time instead, so those commits skip the transcript too.
  const openArtifactRef = useRef(handleOpenArtifact);
  openArtifactRef.current = handleOpenArtifact;
  const openArtifactFromTranscript = useCallback(
    (artifact: Parameters<typeof handleOpenArtifact>[0]) => openArtifactRef.current(artifact),
    []
  );
  // BB-15: main asks this chat's panel to show a tab the agent opened in the Biorouter Browser.
  // The agent drives only a tab the person can see, so the panel opens on it.
  useEffect(() => {
    const agent = window.electron?.browserAgent;
    if (!sessionId || !agent?.onShowTab) return;
    return agent.onShowTab((shown) => {
      if (shown.sessionId !== sessionId) return;
      void openArtifactRef.current({
        kind: 'externalUrl',
        title: shown.title || hostOfUrl(shown.url) || 'Biorouter Browser',
        url: shown.url || 'about:blank',
        viewId: shown.viewId,
        openedBy: 'agent',
      });
    });
  }, [sessionId]);
  // F-15: a subagent's spawn record is the header's "Instructions", its one
  // place. Drawn again as the transcript's first bubble it repeated the whole
  // record (1,774 words in QA). Only the view drops it: the saved chat and its
  // exports keep it.
  const isSubagentTab = subagentChatKind === 'subagent';
  // R2-4: the synthetic "Begin." prompt goes too (`subagentTranscript`).
  const transcriptMessages = useMemo(
    () => (isSubagentTab ? subagentTranscript(messages) : messages),
    [isSubagentTab, messages]
  );
  // R2-1: on a subagent's tab its folder cards say which subagent asks.
  const folderRequester = isSubagentTab
    ? (subagentRoleOf(session?.extension_data) ?? session?.name ?? null)
    : null;
  const transcriptList = useMemo(
    () => (
      <FolderRequesterContext.Provider value={folderRequester}>
        <ProgressiveMessageList
          sessionIncarnation={sessionIncarnation}
          messages={transcriptMessages}
          chat={{ sessionId }}
          toolCallNotifications={toolCallNotifications}
          isUserMessage={isUserRow}
          isStreamingMessage={chatState !== ChatState.Idle}
          chatState={chatState}
          turnStartedAt={turnStartedAt}
          lastMessageAt={lastMessageAt}
          pendingSteer={pendingSteer}
          steerRecoveries={steerRecoveries}
          onSendAgain={subagentTabReadOnly ? undefined : handleSendAgain}
          canStopTurn={!subagentTabReadOnly}
          onRenderingComplete={handleRenderingComplete}
          onMessageUpdate={heldMessageUpdate}
          // Finding 5.1 (the PR author's own follow-up).
          // `ElicitationRequest` resolves a waiting tool
          // through the daemon's human-action endpoint,
          // and it lives INSIDE the transcript, so removing
          // the composer never reached it.
          // `BioRouterMessage` renders the form only when it
          // is handed a submit callback, so withholding the
          // callback withholds the control rather than
          // leaving a Submit that 403s.
          submitElicitationResponse={subagentTabReadOnly ? undefined : submitElicitationResponse}
          onOpenArtifact={openArtifactFromTranscript}
          onRunInTerminal={transcriptRunInTerminal}
          workingDir={sessionWorkingDir}
        />
      </FolderRequesterContext.Provider>
    ),
    [
      transcriptMessages,
      sessionId,
      sessionIncarnation,
      toolCallNotifications,
      chatState,
      turnStartedAt,
      lastMessageAt,
      pendingSteer,
      steerRecoveries,
      subagentTabReadOnly,
      handleSendAgain,
      handleRenderingComplete,
      heldMessageUpdate,
      submitElicitationResponse,
      openArtifactFromTranscript,
      transcriptRunInTerminal,
      sessionWorkingDir,
      folderRequester,
    ]
  );

  const renderChatInput = () => (
    <div
      ref={composerMotionRef}
      data-composer-shell="true"
      className="w-full max-w-measure-chat mx-auto biorouter-chat-composer biorouter-composer-motion"
    >
      {/*
        H3 (2026-09-10 security test drive) — privacy tiers are OFF, where the
        switch is recorded, and whether the app recorded turning it off. Same
        slot, same rails and the same unconditional mount as the note below,
        and first of the two: it is about the whole machine, that one about
        this chat. It renders nothing while the tiers are on.

        ⚠ OUTSIDE the read-only slot below, and that is the point of its own
        "no dismiss control" rule: the condition is standing, so the statement
        of it is too. A subagent's tab in a browser loses its composer, not the
        notice that every gate on this machine is off.
      */}
      <PrivacyTiersOffNote className="mx-3 mb-1" />
      {/*
        SD-8: in a browser, a delegated subagent's chat gets the reason it has
        no composer IN PLACE of everything below — the continuation banner's
        buttons and every write `ChatInput` holds are refused there. Everywhere
        else this renders its children untouched. The shell div stays so the
        composer's motion ref and layout slot are the same either way.
      */}
      <SubagentComposerSlot kind={subagentChatKind}>
        {pendingContinuation && (
          // One line per state; today's full sentence is the help behind it.
          <Note
            tone="neutral"
            role="status"
            className="mx-3 mb-2"
            action={
              <div className="flex gap-2">
                {pendingContinuation.ownership !== 'owned' && (
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      void recoverPendingContinuation('take_over').catch((error) => {
                        toastError({
                          title: 'Could not recover Stop & send',
                          msg: errorMessage(error),
                        });
                      });
                    }}
                  >
                    {summaryCopy.stopAndSend.takeOver}
                  </Button>
                )}
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    void recoverPendingContinuation('abandon').catch((error) => {
                      toastError({
                        title: 'Could not abandon Stop & send',
                        msg: errorMessage(error),
                      });
                    });
                  }}
                >
                  {summaryCopy.stopAndSend.abandon}
                </Button>
              </div>
            }
          >
            <span className="inline-flex items-center gap-1">
              <span>{summaryCopy.stopAndSend[pendingContinuation.ownership]}</span>
              <InfoTip
                label={summaryCopy.stopAndSend.helpLabel}
                help={summaryCopy.stopAndSend.help[pendingContinuation.ownership]}
              />
            </span>
          </Note>
        )}
        {/*
        Issue #56 Gate B. Above the composer, on the composer's own rails, in
        the same slot the Stop-and-send banner already uses — so it sits with
        the control it is about rather than in the transcript, where it would
        scroll away from the chip and gauge it explains.

        ⚠ NOT inside `ChatInput`: that component is one card and a footer line
        held together by a 4px gap, and a block inside it would join the group
        and read as more chrome on the input. The notices stack 4px apart above the
        card (spec 3.7), so one reads as a quiet line over it, not as part of it.

        Mounted unconditionally — it renders nothing when there is nothing to
        say, which is almost always.
      */}
        <PinnedModelNote session={session} reportedByTurn={pinnedModel} className="mx-3 mb-1" />
        <ChatCrewAccessBar access={crewAccess} chatTitle={session?.name} className="mx-3 mb-1" />
        {sessionId && agentReady && (
          <AgentCapabilityControls key={sessionId} sessionId={sessionId} />
        )}
        <PendingChatModelContext.Provider value={pendingChatModelScope}>
          <ChatInput
            sessionIncarnation={sessionIncarnation}
            sessionId={sessionId}
            // The chat stream's own copy of the row, which the reply stream keeps
            // current from turn START. `ChatInput` still reads the tier itself for
            // the callers that thread nothing; this is the fresher of the two.
            sessionRowPrivacyTier={session?.id === sessionId ? session?.privacy_tier : undefined}
            effectiveModel={
              effectiveModel ??
              (!sessionId && pendingChatModel
                ? { provider: pendingChatModel.provider, model: pendingChatModel.name }
                : undefined)
            }
            handleSubmit={handleFormSubmit}
            chatState={chatState}
            setChatState={setChatState}
            onStop={stopStreaming}
            onAbandonContinuation={abandonContinuation}
            submissionBlocked={
              pendingContinuation?.ownership === 'foreign' ||
              pendingContinuation?.ownership === 'settling' ||
              crewAccess.blocksComposer
            }
            onSteer={heldSteer}
            commandHistory={commandHistory}
            initialValue={initialPrompt}
            draftKey={inputDraftKey}
            reasoningDraftKey={reasoningDraftKey}
            setView={setView}
            // While the transcript loads the stream's counters are zero, and
            // the ring read "0 of …" before the chat's own figure (V2-R5-6).
            totalTokens={
              loadingChatRow
                ? (loadingChatRow.total_tokens ?? undefined)
                : (tokenState?.totalTokens ?? session?.total_tokens ?? undefined)
            }
            // The counters and the ledger feed only the footer's cost, which
            // waits for this chat's ledger (V2-R5-5).
            accumulatedInputTokens={footerCost.accumulatedInputTokens}
            accumulatedOutputTokens={footerCost.accumulatedOutputTokens}
            droppedFiles={droppedFiles}
            onFilesProcessed={() => setDroppedFiles([])} // Clear dropped files after processing
            // A loading chat is not an empty one (V2-R5-6).
            messagesLength={messages.length || loadingChatKnownMessages}
            // "Ask a follow-up" under any message the chat shows, the first
            // send's row included; the placeholder only (WS-SUMMARY-4).
            followUp={composerFollowsUp({
              storedMessages: messages.length,
              firstSendShown: !!firstSend.message,
              knownMessages: loadingChatKnownMessages,
            })}
            workingDirLocked={workingDirLocked}
            sessionCosts={footerCost.sessionCosts}
            modelCostRows={footerCost.modelCostRows}
            reloadCost={reloadCost}
            usageLimitNoticeKey={usageLimitNoticeKey}
            workflow={workflow}
            workflowAccepted={!hasNotAcceptedWorkflow}
            initialPrompt={initialPrompt}
            toolCount={toolCount || 0}
            supportsVisionOverride={session ? (sessionSupportsVision ?? false) : undefined}
            supportedInputMimeTypesOverride={sessionSupportedInputMimeTypes}
            // #39 — capture a pre-session directory choice so the first message
            // creates the session in it. Before the customChatInputProps spread,
            // so callers can still override.
            onWorkingDirChange={setPendingWorkingDir}
            autoFocus={autoFocusComposer}
            // The first monitor's way in: the summary's Decisions section is
            // drawn only once the chat has decision calls or monitors.
            // Before the first message the dialog opens in draft mode (DR-33).
            onOpenDecisionMonitors={openMonitors}
            privacyBasis={privacyBasis}
            // DR-33: a new chat's dictation is judged with the decision models its
            // start will carry.
            draftDecisionSettings={draftDecisions?.settings ?? null}
            {...customChatInputProps}
          />
        </PendingChatModelContext.Provider>
      </SubagentComposerSlot>
    </div>
  );

  /*
   * The composer's working status is the COMPOSER'S OWN EDGE now.
   *
   * This used to be a row above the card holding a breathing dot and a label.
   * Three things were wrong with it and none was fixable in place:
   *
   *   1. Its dot was byte-identical to `TurnActivityIndicator`'s, and
   *      `deriveTrailingActivity` only suppresses that one for
   *      `WaitingForUserInput`, `LoadingConversation` and streaming prose — so
   *      for `Thinking`, `Compacting` and all of tool execution, i.e. most of a
   *      turn, both were on screen at once.
   *   2. They sat 8px apart and could not be aligned. This row's `pl-2` put its
   *      pill 12px from the column edge, which is exactly where the composer's
   *      own context row sits; the transcript's pill sits at 4px, which is
   *      exactly where the transcript's content sits. Both were correct, to
   *      different grids. Deleting `pl-2` would have broken this row's
   *      alignment with the composer instead of fixing anything.
   *   3. Returning `null` when idle made the composer jump ~34px on every Send.
   *
   * The edge has none of those problems: there is no second glyph to duplicate,
   * nothing to align, and no height. See the working-edge block in `main.css`
   * for how it stays distinct from the focus edge it shares a border with.
   *
   * `LoadingBioRouter` itself is NOT dead — `Hub` and `ProgressiveMessageList`
   * still use it for "loading chat"/"loading messages", which are not turn
   * states and have no composer edge to ride on.
   */

  if (sessionLoadError) {
    return (
      <div className="h-full flex flex-col min-h-0">
        <MainPanelLayout
          backgroundColor={'bg-background-canvas'}
          removeTopPadding={true}
          {...customMainLayoutProps}
        >
          {renderHeader && renderHeader()}
          {/* The error stays visible: it is the one thing this screen says. */}
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <EmptyState
              icon={AlertCircle}
              title={summaryCopy.loadError.title}
              // The loader's message often starts with the title itself.
              description={sessionLoadError.replace(/^Could not load this chat:\s*/, '')}
              actions={
                <>
                  <Button type="button" variant="secondary" size="sm" onClick={onRetryLoad}>
                    {summaryCopy.loadError.retry}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => {
                      setView('chat');
                    }}
                  >
                    {summaryCopy.loadError.action}
                  </Button>
                </>
              }
            />
          </div>
        </MainPanelLayout>
      </div>
    );
  }

  return (
    // `w-full min-w-0 flex-1` is load-bearing, not decoration. BaseChat used to
    // mount only inside AppLayout's flex COLUMN, where align-items:stretch gave
    // it the full width for free. The chat-groups shell mounts it inside a flex
    // ROW (ChatGroupPane), where width is the MAIN axis: without flex-grow the
    // root defaulted to `flex: 0 1 auto` and hugged its content — 808px (the
    // 760px readable column + 48px of px-6) — then sat at the group's left edge.
    // The transcript's `mx-auto` centred inside THAT 808px box, not the group,
    // so the column read ~134px left-of-centre in a 942px group. min-w-0 is what
    // lets it shrink when the artifact panel takes its share of the row.
    <div className="relative z-[60] h-full flex flex-col min-h-0 w-full min-w-0 flex-1">
      <MainPanelLayout
        backgroundColor={'bg-background-canvas'}
        removeTopPadding={true}
        {...customMainLayoutProps}
      >
        {/* Custom header */}
        {renderHeader && renderHeader()}

        {/* Rung 2's split box. With a preview mounted, `splitPaneProps` stamps
            `data-preview-layout` and main.css turns this box into ONE grid that
            places the header, the preview, the transcript and the composer by
            their `data-preview-area` — beside each other, or the preview in a
            sheet between the header and the transcript. The column and its body
            are flattened (`display: contents`) rather than re-parented, so a
            side ↔ stack crossing moves no DOM node and reloads no figure. */}
        <div
          ref={splitPaneRef}
          {...artifactPanel.splitPaneProps}
          {...summaryRail.splitPaneProps}
          // Both spreads carry a `style`; the second would replace the first, so
          // the two are merged explicitly after them.
          style={{ ...artifactPanel.splitPaneProps.style, ...summaryRail.splitPaneProps.style }}
          className="relative flex flex-1 min-h-0 min-w-0"
        >
          <div data-preview-area="column" className="flex min-w-0 flex-1 flex-col">
            {/* Chat container with sticky workflow header.
                NO `rounded-t-2xl` in the coherent layout, and its removal is a
                bug fix rather than a taste call. This box starts at y=0 with
                `overflow-hidden`, so a 16px top radius CLIPPED the tab band
                inside it — biting two rounded notches out of the band's fill at
                the pane's top corners. It was invisible only while the band and
                this box were both `--background-canvas`; the moment the band took
                the sidebar ground (so the selected tab would have any contrast at
                all), the clip showed as a pale gap in the corner.

                Square is also what the band is FOR: it continues the sidebar's
                titlebar band across the window at the same y, and the sidebar's
                is square. A rounded corner on one half of a continuous edge is
                the seam it was drawn to avoid. The window's own corners are the
                OS's business, not this element's.

                (16px is `--radius-surface` besides, which the radius ladder
                reserves for the artifact/preview sheet — so this was off-spec on
                a second count.) */}
            <div
              data-preview-area="body"
              className="flex flex-col flex-1 min-h-0 relative overflow-hidden bg-background-canvas"
            >
              <div
                data-preview-area="header"
                // Opaque, not frosted. The artifact panel's header sits flush
                // beside this one; a translucent, blurred fill made the two
                // bottom hairlines read at different weights so they never
                // visually aligned (D-18).
                // `h-chrome` (44px), not the `h-[52px]` literal: one of the three
                // bands that drop together (sidebar titlebar band, this header,
                // the artifact strip). They meet at a seam, so they move as one.
                //
                // `bg-sidebar`, NOT `bg-background-canvas`, and this is a real bug
                // fix rather than a preference. The active tab paints
                // `--background-default`; the canvas is ALSO `--background-default`
                // in light mode, so the selected chat tab had zero contrast against
                // its own band and was legible only by its accent underline. The
                // artifact strip never had this problem because `.br-tabstrip`
                // paints `--sidebar` — so the two strips looked like different
                // components for no reason other than which ground they happened
                // to sit on. One ground, one tab treatment, both strips.
                //
                // The band being a step OFF the conversation below it is also what
                // makes the tab read as attached to the content: tab and content
                // share `--background-default`, and the band recedes behind both.
                className="relative z-[var(--z-sticky)] flex h-chrome flex-shrink-0 items-center gap-3 border-b border-border-subtle bg-sidebar pr-4"
                // THIS ROW MUST NOT DECLARE `-webkit-app-region: drag` (#74).
                //
                // It used to, and with the sidebar collapsed its border box
                // starts at x=0 — so its drag rect covered the floating
                // titlebar controls (sidebar toggle + New Window, x 100–156).
                // Electron folds app-region rects in TREE order, unioning
                // `drag` and subtracting `no-drag`, so a later `drag` re-covers
                // an earlier `no-drag` no matter what the z-index says. The
                // controls are mounted earlier (AppLayout renders them before
                // SidebarInset), so this row won and both buttons went dead at
                // the OS level: measured with real CGEventPost input, ZERO
                // events reached the renderer and a press-drag moved the
                // window instead. Collapsing the sidebar made the control that
                // un-collapses it unreachable — a one-way door.
                //
                // The fix is geometric, and it has to hold for BOTH drag rects
                // in this row: neutralising only one leaves the other lethal
                // (measured — see the truth table on the strip wrap in
                // ChatTabStrip.tsx). Padding lives INSIDE the border box, so a
                // padded reserve is still inside the draggable rect; a margin
                // is outside it. Every `drag` rect here is therefore pushed
                // right by the reserve via a MARGIN, so none of them can reach
                // the controls. The border and background still span the full
                // width — insetting this element itself would have put a
                // 172px gap in the bottom hairline.
                style={{ paddingLeft: 0 } as React.CSSProperties}
              >
                {/* The strip renders HERE, in place of the pill. Do not move
                    renderSessionHeaderActions() out of this row — it closes
                    over BaseChat-local state, and hoisting the strip above
                    BaseChat instead would produce two 44px bars. */}
                {renderSessionTitle ? (
                  renderSessionTitle()
                ) : (
                  <div
                    className="min-w-0 flex-1"
                    // The pill path's own drag rect, carrying the reserve as a
                    // MARGIN so it starts past the titlebar controls (#74).
                    // The strip path does the same on its own wrap.
                    style={
                      {
                        marginLeft: sessionPillPaddingLeft,
                        WebkitAppRegion: 'drag',
                      } as React.CSSProperties
                    }
                  >
                    <SessionNamePill
                      name={session?.name || 'New chat'}
                      onRename={handleRename}
                      onDiverge={handleTitleDiverge}
                      canDiverge={canDivergeSession}
                      // Undefined until the session loads — the pill stays
                      // silent rather than asserting Public (issue #56).
                      privacyTier={session?.privacy_tier}
                      privacyHelp={privacyBasis ? privacyBasisTip(privacyBasis) : undefined}
                      // DR-26's third axis. Null for a public model — which has
                      // no affiliation — and null until the provider row loads.
                      affiliation={boundAffiliation}
                      className="w-fit max-w-[min(520px,calc(100%-16px))]"
                    />
                  </div>
                )}
                {renderSessionHeaderActions()}
              </div>
              {subagent.isSubagent && subagent.parentSessionId && (
                // Wrapped so rung 2's grid places the subagent's second header
                // band as one item under the first. The grids put this cell on
                // the transcript's track only (never across the rail), and its
                // `px-1` is the scroll root's: with the header's own `px-6` the
                // line gets the transcript's 28px a side, so it starts on the
                // column's left edge at every width (vision V2-R2-3).
                <div
                  data-preview-area="subheader"
                  className="flex-shrink-0 px-1"
                  style={chatPendingStyle}
                >
                  <SubagentTabHeader
                    sessionId={sessionId}
                    parentSessionId={subagent.parentSessionId}
                    spawnContext={subagent.spawnContext}
                    extensions={subagent.extensions}
                    knowledgeBases={extractKnowledgeBases(subagent.spawnContext)}
                    // The store's own predicate, NOT `!== ChatState.Idle`: every
                    // session load starts in LoadingConversation, so the naive
                    // form offered Stop for the whole of every subagent tab open
                    // — a kill switch for a turn that had already finished.
                    running={isRunningState(chatState)}
                    onOpenParent={() =>
                      // The reducer's own DEDUPE rule makes this "open or focus":
                      // a sessionId already open anywhere activates that tab (and
                      // focuses its group) instead of opening a second one.
                      chatGroups?.dispatch({
                        type: 'openTab',
                        payload: { sessionId: subagent.parentSessionId! },
                      })
                    }
                    onStop={() => void subagent.stop()}
                  />
                </div>
              )}
              {isCleanConversation ? (
                <div
                  className="biorouter-clean-conversation flex-1 min-h-0 flex items-center justify-center overflow-y-auto px-4 py-10 sm:px-6 sm:py-16"
                  data-preview-area="transcript"
                  data-preview-transcript=""
                  onDrop={handleDrop}
                  onDragOver={handleDragOver}
                  data-drop-zone="true"
                >
                  <div className="biorouter-clean-conversation-content w-full max-w-measure-chat flex flex-col items-center gap-6 -translate-y-10 sm:-translate-y-12">
                    {/* The greeting takes the `title` role (24/32, regular)
                        rather than spelling out a size, weight and tracking. */}
                    {!suppressGreeting && (
                      <Greeting
                        key={terminalKey ?? sessionId}
                        tabId={terminalKey}
                        className={cn('text-center text-title')}
                      />
                    )}
                    {renderChatInput()}
                  </div>
                </div>
              ) : (
                <ScrollArea
                  ref={scrollRef}
                  // `relative`: the transcript cell is the positioned box the
                  // find-in-chat overlay pins itself to (top right), so the bar
                  // floats over the conversation instead of pushing it.
                  className={`flex-1 min-h-0 relative ${contentClassName}`}
                  autoScroll
                  // Keeps the line against the composer where it is when the
                  // viewport changes height: under a stacked preview always, and
                  // otherwise while the reader follows the newest line (V2-R6-1).
                  anchorBottomOnResize={transcriptFollow.anchorBottomOnResize}
                  onScrollChange={transcriptFollow.onScrollChange}
                  // A row the person did not cause, landing after they could be
                  // reading (a model that failed to restore), is added below the
                  // fold instead of following it there (useLateRowHold, V2-R9-2).
                  followGrowth={transcriptFollow.followGrowth}
                  onDrop={handleDrop}
                  onDragOver={handleDragOver}
                  data-drop-zone="true"
                  data-preview-area="transcript"
                  data-preview-transcript=""
                  paddingX={6}
                  paddingY={0}
                >
                  <div className="biorouter-chat-column mx-auto w-full max-w-measure-chat">
                    {workflow?.title && (
                      <div className="sticky top-0 z-10 bg-background-canvas mb-4 pt-2 text-secondary">
                        <WorkflowHeader title={workflow.title} />
                      </div>
                    )}

                    {workflow && (
                      <div className={hasStartedUsingWorkflow ? 'mb-6' : ''}>
                        <WorkflowActivities
                          append={(text: string) => heldSubmit(text)}
                          activities={
                            Array.isArray(workflow.activities) ? workflow.activities : null
                          }
                          title={workflow.title}
                          parameterValues={session?.user_workflow_values || {}}
                        />
                      </div>
                    )}

                    {messages.length > 0 || workflow || turnError || firstSend.message ? (
                      <StoredTurnErrorRetryContext.Provider value={storedTurnErrorRetry}>
                        <SearchView>
                          <>
                            {/* A new chat's first message while the chat is
                                created and loaded, then the stored row in its
                                place (summary/useFirstSend.ts, V2-R8-2). */}
                            {firstSend.message ? (
                              <FirstSendTranscript
                                message={firstSend.message}
                                sessionId={sessionId}
                                onOpenArtifact={openArtifactFromTranscript}
                                workingDir={sessionWorkingDir}
                              />
                            ) : (
                              transcriptList
                            )}
                            {/* §6.1b: skeleton cards for tool calls whose args
                                are still streaming. They sit at the tail of the
                                transcript and vanish as each authoritative
                                request lands (removed by id in the store). */}
                            <PendingToolCallList pending={pendingToolCalls} />
                            {turnErrorRow && (
                              <ChatTurnError error={turnErrorRow} onRetry={heldRetryTurn} />
                            )}
                            {/* F5: a CONFIRMED Stop's outcome, in the slot a
                                failed Stop's notice takes. Transient — the
                                store decides when it shows and when it goes.
                                Item 7: the daemon now stores the notice, and
                                the transcript's own row is the line; this is
                                the fallback for a Stop that returned no
                                record, never a second copy beside it. */}
                            {stopConfirmed && !transcriptEndsStopped(messages) && (
                              <ChatTurnStopped />
                            )}
                          </>
                        </SearchView>
                        {/* No tail spacer: the composer bar's `pt-7` owns
                            the distance to the composer, at every scroll
                            position. */}
                      </StoredTurnErrorRetryContext.Provider>
                    ) : null}
                  </div>
                </ScrollArea>
              )}
            </div>

            {!isCleanConversation && (
              // `pt-7` is the whole distance from the transcript to the
              // composer, and the only box that declares any of it (the scroll
              // root's bottom padding and a tail spacer used to add to it, and
              // nobody chose the 80px they summed to). It pairs with the
              // composer's own 4px gap between its card and its footer line:
              // tight inside, wide outside, so the composer reads as one object
              // apart from the conversation. On the bar rather than in the
              // scroll content, because the bar's padding holds at every scroll
              // position and a spacer inside the transcript scrolls away.
              //
              // Its side gutters are the transcript's chrome, to the pixel:
              // half of `CHAT_COLUMN_CHROME` (the scroll root's `px-1` plus the
              // viewport's `px-6`, 28px a side). Both boxes cap at the 760px
              // measure, so above an 816px cell any gutter looked right; below
              // it the bar's old 24px made the composer 8px wider than the
              // column and 4px left of it (vision V2-R2-1). Inline, from the
              // constant, so the two cannot drift and no new utility class has
              // to be generated.
              <div
                data-preview-area="composer"
                className="biorouter-chat-composer-bar flex-shrink-0 pb-6 pt-7 bg-background-canvas"
                style={{ paddingInline: CHAT_COLUMN_CHROME / 2, ...chatPendingStyle }}
                aria-busy={chatPending || undefined}
              >
                {renderChatInput()}
              </div>
            )}
          </div>

          {/* The chat's monitors. Mounted here, not inside the summary: the
              popover form of the summary unmounts when it closes, and the
              dialog would go with it. */}
          {/* Before the first message: the draft the start will carry (DR-33). */}
          {!sessionId ? (
            <DraftMonitorsDialog
              open={monitorsOpen}
              onOpenChange={setMonitorsOpen}
              provider={pendingChatModel?.provider ?? currentProvider}
              model={pendingChatModel?.name ?? currentModel}
              chatModelName={pendingChatModel?.alias ?? pendingChatModel?.name ?? currentModel}
              draft={draftDecisions}
              onDraftChange={setDraftDecisions}
            />
          ) : null}
          {publicDecisionConfirm.dialog}
          <MonitorsDialog
            open={monitorsOpen && !!sessionId}
            onOpenChange={setMonitorsOpen}
            sessionId={sessionId}
            chatTier={
              session?.privacy_tier === 'private'
                ? 'private'
                : session?.privacy_tier === 'public'
                  ? 'public'
                  : null
            }
            settings={sessionDecisions.data?.settings ?? null}
            // The tip beside "This chat will be public" names the chat's model as
            // the model chip does (gpt-5.5), not "its language model".
            chatModelName={currentModel ? modelDisplayName(currentModel) : null}
            // A subagent's own monitors never reach subagents of its own, so the
            // dialog offers no "Also watch the subagents" there.
            isSubagentChat={subagentChatKind === 'subagent'}
            onSaved={(stored) => {
              sessionDecisions.applySettings(stored);
              sessionDecisions.refresh();
            }}
          />

          <PhaseGateDialog
            open={gatePhaseId !== null}
            onOpenChange={(open) => {
              if (!open) setGatePhaseId(null);
            }}
            sessionId={sessionId}
            phase={gatePhase}
            phases={sessionSubagents.data?.plan?.phases}
            chatTier={
              session?.privacy_tier === 'private'
                ? 'private'
                : session?.privacy_tier === 'public'
                  ? 'public'
                  : null
            }
            onOpenHistory={openDecisionHistory}
            onChanged={() => {
              // The plan changed (a phase closed, a gate went or came): read it,
              // and the gate rows of the Decisions section with it.
              sessionSubagents.refresh();
              sessionDecisions.refresh();
            }}
          />

          {/* Rung 0: the docked summary, its own grid column between the
              conversation and the preview (summary/summaryRail.css). */}
          {summaryRail.rendered && (
            <ChatSummaryRail
              data-preview-area="rail"
              id={summaryRailId}
              still={summaryRail.still}
              state={summaryRail.state}
              onExited={summaryRail.onExited}
              {...summaryProps}
            />
          )}

          {presentedArtifact && artifactPanelEnabled && (
            <ArtifactViewer
              {...artifactPanel.viewerProps}
              // Chat-only, and the reason the panel's repair listener exists at
              // all: a read-only transcript passes nothing here, so
              // ArtifactViewer never installs the postMessage listener.
              //
              // Finding 5.2 (the PR author's own follow-up). A subagent's tab in
              // a browser is a LIVE chat by every other measure, so
              // `shouldAutoRepairArtifact` would happily fire inside the child's
              // running turn and feed the broken figure back to it through
              // `/reply`. That is the one write the composer's removal could not
              // reach, because nobody clicks it — a figure failing to render is
              // the trigger. Same instrument as the read-only transcripts: pass
              // nothing, and the listener is never installed.
              onRenderError={subagentTabReadOnly ? undefined : handleArtifactRenderError}
              onLiveBrowserShareChange={setLiveBrowserShare}
              onFilePreviewRevisionChange={setFilePreviewRevision}
              refreshRevision={artifactRefreshRevision}
              // Chat-only, for the same reason as onRenderError above: it is
              // what enables the annotate control, and a saved transcript has
              // no running conversation to attach a region to.
              sessionId={sessionId}
            />
          )}
        </div>
        {/* The global dock renders ONCE in the shell, below all the groups. When
            it exists this chat must not render a second one — N groups would
            mean N docks stacked inside N panes, which is the opposite of "the
            panel stays global, spans all groups". */}
        {!terminalDock && (
          <InAppTerminalDock
            dockKey={terminalDockKey}
            open={isTerminalDockOpen}
            workingDir={sessionWorkingDir}
            onClose={() => setIsTerminalDockOpen(false)}
          />
        )}
      </MainPanelLayout>

      {/*
        Issue #56, DR-17 requirement 3 — the one-time disclosure of what a
        non-private model can reach, shown before the first turn on it. Once it
        is up it is modal and nothing can be sent behind it; the gate's own doc
        comment states exactly how far "before" reaches and why it stops there.

        ⚠ `session?.provider_name`, never `session?.privacy_tier`. The tier is
        the chat's ratcheted CLASSIFICATION and starts `public` on every fresh
        chat, including one bound to Versa; a gate keyed on it would put a
        "this model is not hosted by your institution" dialog over the one
        provider this feature exists to make safe to use.

        ⚠ It is NOT behind the master privacy switch. DR-15 turns off gates, the
        ratchet and refusals; it does not turn off the truth, and with
        enforcement off the exposure is larger, not smaller.

        ⚠ This is the SECOND of two mounts, and on its own it was too late.
        `session` is filled from `/agent/resume`, so on a fresh install there is
        no row, no `provider_name` and no dialog until the first turn has already
        gone out — a receipt. `App.tsx` mounts an `AppNonPrivateModelDisclosureGate`
        keyed on the CONFIGURED provider, which lands before any chat exists;
        this mount stays because a chat's own picker can bind a public provider
        on a machine whose default is private. `useSoleDisclosurePresenter`
        keeps the two to one dialog.

        ⚠ T3-SH-1: and before this chat has a session, the model HELD for it.
        A pick made in an unsent chat is bound in the same click that sends its
        first message, so keyed on the session alone the dialog came up over
        the answer. The send checks the same thing (`heldModelMayBeSent`).
      */}
      <NonPrivateModelDisclosureGate
        providerName={session?.provider_name ?? (sessionId ? null : pendingChatModel?.provider)}
      />

      {workflow && (
        <WorkflowWarningModal
          isOpen={!!hasNotAcceptedWorkflow}
          onConfirm={() => handleWorkflowAccept(true)}
          onCancel={() => handleWorkflowAccept(false)}
          workflowDetails={{
            title: workflow.title,
            description: workflow.description,
            instructions: workflow.instructions || undefined,
            // The monitors and phase plan the workflow starts this chat with.
            supervision: {
              decisionSettings: workflow.decision_settings,
              orchestrationPlan: workflow.orchestration_plan,
            },
          }}
          hasSecurityWarnings={hasWorkflowSecurityWarnings}
        />
      )}

      {workflow?.parameters && workflow.parameters.length > 0 && !session?.user_workflow_values && (
        <ParameterInputModal
          parameters={workflow.parameters}
          onSubmit={setWorkflowUserParams}
          onClose={() => setView('chat')}
          initialValues={
            (window.appConfig?.get('workflowParameters') as Record<string, string> | undefined) ||
            undefined
          }
        />
      )}

      <CreateWorkflowFromSessionModal
        isOpen={isCreateWorkflowModalOpen}
        onClose={() => setIsCreateWorkflowModalOpen(false)}
        sessionId={chat.sessionId}
        onWorkflowCreated={handleWorkflowCreated}
      />

      {sessionId && diagnosticsOpen && (
        <DiagnosticsModal
          isOpen={diagnosticsOpen}
          onClose={() => setDiagnosticsOpen(false)}
          sessionId={sessionId}
          privacyTier={session?.privacy_tier}
        />
      )}

      {workflow && showEditWorkflowModal && (
        <CreateEditWorkflowModal
          isOpen={showEditWorkflowModal}
          onClose={() => setShowEditWorkflowModal(false)}
          workflow={workflow}
        />
      )}
    </div>
  );
}

/** A page's host, for the panel tab of an agent tab that has no title yet. */
function hostOfUrl(url: string): string {
  try {
    return new URL(url).hostname;
  } catch {
    return '';
  }
}

export default function BaseChat(props: BaseChatProps) {
  // A session that failed to load is retried by mounting the chat again, the
  // same remount a tab switch makes: the stream's `loadSession` runs on mount,
  // clears the error and fetches the session afresh.
  const [loadAttempt, setLoadAttempt] = useState(0);
  return (
    <BaseChatContent
      key={loadAttempt}
      {...props}
      onRetryLoad={() => setLoadAttempt((attempt) => attempt + 1)}
    />
  );
}
