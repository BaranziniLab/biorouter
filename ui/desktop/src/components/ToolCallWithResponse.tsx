import './tool-call.css';
import { A2UIResource } from '../a2ui/Answer';
import { inlinePages, isOwnFigure } from '../a2ui/hostFigure';
import { reservedResource, selectToolSurface } from '../a2ui/toolResource';
import type { Prompt } from '../a2ui/protocol';
import {
  isCodeExecutionTool,
  operationFromToolResult,
  operationFailureText,
  parseOperationOutcome,
  type OperationOutcome,
} from '../utils/operationOutcome';
import { ToolContentPreview } from './ToolContentPreview';
import { ToolCallStatus } from './ToolCallStatusIndicator';
import { parseToolName, toolGlyphFor } from '../utils/toolGlyph';
import React from 'react';
import { Prism as SyntaxHighlighter } from 'react-syntax-highlighter';
import { useResolvedTheme, useThemeFamily } from '../contexts/ThemeContext';
import {
  CODE_FONT_FAMILY,
  CODE_FONT_SIZE,
  CODE_LINE_HEIGHT,
  codeThemesByFamily,
} from '../styles/codeTheme';
import { ToolCallArguments, ToolCallArgumentValue } from './ToolCallArguments';
import MarkdownContent from './MarkdownContent';
import {
  ToolRequestMessageContent,
  ToolResponseMessageContent,
  NotificationEvent,
} from '../types/message';
import { toolIdentifierToTitleCase } from '../utils';
import { extensionDisplayName } from './settings/extensions/extensionDisplayName';
import { SettingsToolRowActions } from './settings/toolRow/SettingsToolRowActions';
import { isSettingsRowItem, settingsToolRowFrom } from './settings/toolRow/settingsToolRow';
import { isBrowserSurface } from '../utils/surface';
import { useNavigate } from 'react-router-dom';
import { Button } from './ui/button';
import {
  crewSelectRouteState,
  isCrewRouteId,
  type CrewSelectTarget,
} from './crew/state/useCrewConnections';
import { LoadingStatus } from './ui/Dot';
import { Progress as ProgressBarPrimitive } from './ui/progress';
import { AlertTriangle, FileText } from './icons/app-icons';
import MCPUIResourceRenderer from './MCPUIResourceRenderer';
import { isUIResource } from '@mcp-ui/client';
import { CallToolResponse, Content, EmbeddedResource } from '../api';
import { InlineFigure } from './artifacts/InlineFigure';
import type { ArtifactSource } from './artifacts/artifactTypes';
import {
  basenameFromPath,
  fileArtifactPathsFromSuccessfulToolCall,
  PROVIDER_EXECUTED_KEY,
} from './artifacts/artifactUtils';
import { pictureMark } from '../utils/pictureMark';
import { crossAffiliationOffer } from '../utils/crossAffiliation';
import { personFacingToolError } from '../utils/repetitionStop';
import { CrossAffiliationAcceptCard } from './privacy/CrossAffiliationAcceptCard';
import { spawnRefusalHint } from './subagent/spawnRefusalHint';
import { unwrapGuardrailFrameInContent } from '../utils/guardrailFrame';
import { sanitizeUntrustedLabel, stripHiddenCharacters } from '../utils/untrustedText';
import { TranscriptRow, TranscriptRowSection } from './TranscriptRow';
import {
  DecideToolSummary,
  decideCallMeta,
  summarizeDecideCall,
} from './decisions/DecideToolSummary';
import { DECIDE_TOOL_NAME } from './decisions/decisionWire';
import {
  ModelCheckToolSummary,
  isModelCheckCall,
  modelCheckMeta,
  parseModelCheckProgress,
  parseModelCheckResult,
  summarizeModelCheckCall,
  useModelSetupIsTheirs,
} from './models/ModelCheckToolSummary';
import { InfoTip } from './ui/info-tip';
import { acceptTerms, keepTerms, undoAgentAdd } from './dictionary/useDictionary';
import { openDictionaryPage } from './dictionary/navigation';
import { toastError } from '../toasts';
import {
  ARTIFACT_CARD_COPY,
  FIGURE_COPY,
  FIGURE_NAMES,
  TOOL_ROW_COPY,
  inSentence,
  sentenceStart,
  spellServerName,
  stepActionPhrase,
  toolActionPhrase,
  toolCallNameWords,
  toolNamePhrase,
  toolNameWords,
  toolRowLabel,
  toolServerName,
  type ToolRowState,
} from './toolCallCopy';

/**
 * The tool card's own status vocabulary. `interrupted` extends the shared
 * `LoadingStatus` for the one case only a tool card has: the turn ended without
 * a tool response ever arriving. It renders through the (previously
 * unreachable) `pending` dot rather than claiming success.
 */
type ToolLoadingStatus = LoadingStatus | 'interrupted';

interface ToolGraphNode {
  tool: string;
  description: string;
  depends_on: number[];
}

/**
 * One executed sub-call of a coordinated `execute_code` step (#28), recorded
 * by the backend in the result meta under `biorouter/tool-calls`.
 */
type ExecutedToolCall = {
  tool: string;
  /** The exact JSON arguments string (backend-truncated at ~2 KB). */
  args?: string;
  status: 'ok' | 'error';
  /** The real error text for a failed call. */
  error?: string;
  resultBytes?: number;
  todoTask?: { id: string; title: string };
  /** The items a batched `todo_update` (several `updates`) changed. */
  todoTasks?: { id: string; title: string }[];
  operation?: OperationOutcome;
};

const MAX_EXECUTED_ARGUMENT_BYTES = 2048 + 3; // Backend cap plus a UTF-8 ellipsis.
const MAX_EXECUTED_TASK_ID_BYTES = 64;
const MAX_EXECUTED_TASK_TITLE_BYTES = 512;

type ResultMeta = {
  'biorouter/tool-calls'?: unknown;
  'biorouter/tool-calls-dropped'?: unknown;
};

type ToolResultWithMeta = {
  status?: string;
  value?: CallToolResponse & {
    _meta?: ResultMeta;
  };
};

interface ToolCallWithResponseProps {
  /** Only a verified transcript pair may supply an A2UI resource. */
  allowA2UI?: boolean;
  onA2UIPrompt?: Prompt;
  sessionId?: string;
  isCancelledMessage: boolean;
  toolRequest: ToolRequestMessageContent;
  toolResponse?: ToolResponseMessageContent;
  notifications?: NotificationEvent[];
  isStreamingMessage?: boolean;
  /**
   * Whether the CHAT TURN is still running (chat-level `chatState !== Idle`),
   * as opposed to `isStreamingMessage`, which only says "this message is
   * currently the last one". Tool status must key off the turn: a tool call
   * keeps executing long after its message stops being last. Defaults to
   * false so a read-only replay never spins.
   */
  turnActive?: boolean;
  /**
   * Whether the row is in the person's live chat. Only a live chat draws a control that acts now
   * on what the row reports (a settings change's Undo and Open in Settings). History and a
   * schedule's run detail pass the chat's real session id (for scrolling and Branch), so a session
   * id alone cannot tell a record from a live chat. Defaults to false: a record never acts.
   */
  liveChat?: boolean;
  onOpenArtifact: (artifact: ArtifactSource) => void;
  workingDir?: string;
}

function recordOf(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : null;
}

function normalizeToolGraph(value: unknown): ToolGraphNode[] {
  if (!Array.isArray(value)) return [];

  return value.flatMap((candidate) => {
    const node = recordOf(candidate);
    if (!node) return [];

    const dependencies = Array.isArray(node.depends_on)
      ? node.depends_on.filter(
          (dependency): dependency is number =>
            typeof dependency === 'number' && Number.isInteger(dependency) && dependency >= 0
        )
      : [];

    return [
      {
        tool: typeof node.tool === 'string' && node.tool.trim() ? node.tool : 'Unspecified tool',
        description:
          typeof node.description === 'string' && node.description.trim()
            ? node.description
            : 'No description was provided.',
        depends_on: dependencies,
      },
    ];
  });
}

function isBoundedMetadataText(value: unknown, maxBytes: number): value is string {
  if (typeof value !== 'string' || !value.length || value.length > maxBytes) return false;
  let bytes = 0;
  for (const character of value) {
    const point = character.codePointAt(0) ?? 0;
    if (point >= 0xd800 && point <= 0xdfff) return false;
    bytes += point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4;
    if (bytes > maxBytes) return false;
  }
  return true;
}

type ExecutedTodoTasks = Pick<ExecutedToolCall, 'todoTask' | 'todoTasks'>;

/**
 * The ids a `todo_update` call named, as it spelled them (string ids only):
 * the top-level `id` and every `updates[].id`.
 */
function namedTodoIds(args: Record<string, unknown>): string[] {
  const updates = Array.isArray(args.updates) ? args.updates : [];
  const ids: string[] = [];
  for (const value of [args.id, ...updates.map((entry) => recordOf(entry)?.id)]) {
    if (typeof value !== 'string') continue;
    const id = value.replace(/^#/, '');
    if (isBoundedMetadataText(id, MAX_EXECUTED_TASK_ID_BYTES) && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** A recorded task, kept only when the call named its id and its title is usable text. */
function verifiedTodoTask(value: unknown, ids: string[]): { id: string; title: string } | null {
  const task = recordOf(value);
  if (
    !task ||
    Array.isArray(task) ||
    typeof task.id !== 'string' ||
    !ids.includes(task.id) ||
    !isBoundedMetadataText(task.title, MAX_EXECUTED_TASK_TITLE_BYTES) ||
    !task.title.trim()
  ) {
    return null;
  }
  return { id: task.id, title: task.title };
}

/**
 * The checklist items a successful nested `todo_update` changed, from the
 * backend's verified projection: `todo_task` for one item, `todo_tasks` for a
 * batch of several. Each is checked again against the ids the recorded
 * arguments name, so a title never attaches to an item the call did not touch.
 */
function normalizeExecutedTodoTasks(record: Record<string, unknown>): ExecutedTodoTasks {
  if (
    record.tool !== 'todo__todo_update' ||
    record.status !== 'ok' ||
    !isBoundedMetadataText(record.args, MAX_EXECUTED_ARGUMENT_BYTES)
  ) {
    return {};
  }
  const args = parsedCallArguments(record.args);
  if (!args || Array.isArray(args)) return {};
  const ids = namedTodoIds(args);
  if (ids.length === 0) return {};
  const todoTask = verifiedTodoTask(record.todo_task, ids) ?? undefined;
  const todoTasks = Array.isArray(record.todo_tasks)
    ? record.todo_tasks.flatMap((task) => verifiedTodoTask(task, ids) ?? [])
    : [];
  return { todoTask, todoTasks: todoTasks.length > 0 ? todoTasks : undefined };
}

/**
 * Executed sub-call telemetry from the result meta (#28). The meta is untyped
 * wire data, so anything malformed is dropped rather than crashing the card.
 */
function normalizeExecutedCalls(value: unknown): ExecutedToolCall[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((candidate): ExecutedToolCall[] => {
    const record = recordOf(candidate);
    if (!record || typeof record.tool !== 'string' || !record.tool.trim()) return [];
    return [
      {
        tool: record.tool,
        args: typeof record.args === 'string' && record.args.trim() ? record.args : undefined,
        status: record.status === 'error' ? 'error' : 'ok',
        error: typeof record.error === 'string' && record.error.trim() ? record.error : undefined,
        resultBytes: typeof record.result_bytes === 'number' ? record.result_bytes : undefined,
        ...normalizeExecutedTodoTasks(record),
        operation: parseOperationOutcome(record.operation) ?? undefined,
      },
    ];
  });
}

/**
 * Who ran a mirrored call, and therefore which guarantees hold.
 *
 * `bridged` — it crossed Biorouter's tool bridge and passed its inspectors,
 * permission mode, `.biorouterignore`, vault and privacy Gate C. Identical in
 * every way to a call an API provider made, so it MUST render identically: no
 * badge, no extra chrome.
 *
 * `child` — it ran inside the child agent's own sandbox (Codex's
 * `exec`/`apply_patch`, or an MCP server configured in the user's own
 * `~/.codex/config.toml`) and passed NONE of those gates. That is the one
 * honest difference in this feature, and the card says so.
 */
export type ProviderExecution = 'bridged' | 'child';

/**
 * Read the mirror marker off a request/response pair.
 *
 * Both halves are stamped, so a row read on its own carries its own provenance.
 * An unrecognised value is `null` — the same fail-safe direction the backend
 * takes: we only claim a provenance we positively recognise.
 *
 * ⚠ **If the two halves disagree, `child` wins.** This is a safety label, so the
 * fail-safe direction is to under-claim: saying "BioRouter gated this" about a
 * call it never inspected is the one thing this label must never do, whereas an
 * unnecessary "not gated" note is merely noise. Today's decoders stamp one
 * execution kind on both halves, so a disagreement means something is already
 * wrong — which is exactly when the cautious reading matters.
 */
export function providerExecutionOf(
  toolRequest?: Pick<ToolRequestMessageContent, 'metadata'>,
  toolResponse?: Pick<ToolResponseMessageContent, 'metadata'>
): ProviderExecution | null {
  let seen: ProviderExecution | null = null;
  for (const carrier of [toolRequest, toolResponse]) {
    const value = carrier?.metadata?.[PROVIDER_EXECUTED_KEY];
    if (value === 'child') return 'child';
    if (value === 'bridged') seen = 'bridged';
  }
  return seen;
}

function normalizedToolResultValue(toolResult: unknown): Record<string, unknown> | null {
  const result = recordOf(toolResult);
  if (!result) return null;
  if (result.status === 'error') return null;
  if (result.status === 'success') return recordOf(result.value);
  return result;
}

function getToolResultContent(toolResult: unknown): Content[] {
  const value = normalizedToolResultValue(toolResult);
  if (!Array.isArray(value?.content)) {
    return [];
  }

  return collapseRepeatedUnaddressedText(
    value.content
      .filter((item): item is Content => {
        if (!recordOf(item)) return false;
        const annotations = (item as { annotations?: { audience?: string[] } }).annotations;
        return (
          annotations?.audience == null ||
          (Array.isArray(annotations.audience) && annotations.audience.includes('user'))
        );
      })
      // Every surface that shows a person tool text reads it through here — the
      // markdown view, the resource JSON dump, the error banner, and the saved
      // and shared transcript replays that reuse this component. So the
      // untrusted-data frame the backend wraps around every result comes off
      // here, once, rather than at four call sites that would drift. Only the
      // frame: a `[BIOROUTER GUARDRAIL]` warning above it is the user's to read
      // and is left in place. Nothing on the model's path passes through this
      // function.
      .map(unwrapGuardrailFrameInContent)
  );
}

/** A plain text block's text when it names no audience, else null. */
function unaddressedText(content: Content): string | null {
  const record = content as Record<string, unknown>;
  if (typeof record.text !== 'string' || 'data' in record || 'resource' in record) return null;
  const annotations = recordOf(record.annotations);
  return annotations?.audience ? null : record.text;
}

/**
 * Folds a text block that repeats the block just before it, when neither names
 * an audience, so a person reads one output once (V2-R7-5).
 *
 * The developer shell answers twice, once addressed to the model and once to
 * the person, and the audience filter above keeps only the second. A bridged
 * coding-agent call whose child's echo is stored in place of Biorouter's own
 * result (`stored_bridged_result` in `coding_agent/mirror.rs` falls back to it)
 * keeps both texts and drops both labels, so the well drew two identical
 * "Output" sections. Only an unlabelled repeat folds: blocks a tool addressed
 * on purpose, blocks that differ, and anything that is not plain text stay as
 * the tool sent them.
 */
function collapseRepeatedUnaddressedText(contents: Content[]): Content[] {
  const kept: Content[] = [];
  for (const content of contents) {
    const text = unaddressedText(content);
    const previous = kept.length > 0 ? unaddressedText(kept[kept.length - 1]) : null;
    if (text !== null && previous !== null && text.trim() === previous.trim()) continue;
    kept.push(content);
  }
  return kept;
}

function displayError(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error;
  const record = recordOf(error);
  if (typeof record?.message === 'string' && record.message.trim()) return record.message;
  try {
    const serialized = JSON.stringify(error);
    if (serialized && serialized !== '{}') return serialized;
  } catch {
    return 'The tool returned an unreadable error.';
  }
  return 'The tool call failed without an error message.';
}

/**
 * What Biorouter itself puts in a failed call's `data`: the error taxonomy's
 * envelope (`ENVELOPE_KEY` in `crates/biorouter/src/agents/tool_errors.rs`),
 * which repeats the message, and the agent loop's execution audit
 * (`biorouterToolExecution` in `agents/agent.rs`). Neither is for a person.
 */
const BIOROUTER_ERROR_DATA_KEYS: ReadonlySet<string> = new Set(['error', 'biorouterToolExecution']);

/**
 * A failed call's text, for the card.
 *
 * The wire's `error` is the error's display, `<code>: <message>(<data>)`: a
 * protocol code in front and the data as JSON behind. A refused subagent read
 * "-32602: [tool_error …] … This chat is private, … ({"error":{…}})", the
 * header in the middle where nothing strips it and its own sentence repeated as
 * JSON. When the data holds only what Biorouter added, `error_data.message`
 * says everything the display does, and the card reads that. Data a tool sent
 * itself may explain the failure, so then the display is kept, as it is for a
 * chat saved before `error_data` existed.
 */
function failedCallText(result: Record<string, unknown>): unknown {
  const errorData = recordOf(result.error_data);
  const message = errorData?.message;
  if (typeof message !== 'string' || !message.trim()) return result.error;
  const data = errorData?.data;
  if (data === undefined || data === null) return message;
  const fields = recordOf(data);
  if (
    fields &&
    !Array.isArray(data) &&
    Object.keys(fields).every((key) => BIOROUTER_ERROR_DATA_KEYS.has(key))
  ) {
    return message;
  }
  return result.error;
}

function getToolResultError(toolResult: unknown): string | null {
  const result = recordOf(toolResult);
  if (!result) return null;
  if (result.status === 'error') return displayError(failedCallText(result));

  const value = normalizedToolResultValue(result);
  // `isError` is the wire spelling: rmcp serialises CallToolResult with
  // rename_all = "camelCase", so every live and persisted tool result uses it.
  // `is_error` is kept for tolerance of any snake_case producer.
  if (value?.isError !== true && value?.is_error !== true) return null;
  const text = getToolResultContent(result)
    .flatMap((content) =>
      'text' in content && typeof content.text === 'string' ? [content.text] : []
    )
    .join('\n')
    .trim();
  if (text) return text;
  // No user-audience error text exists. Content marked assistant-only was
  // deliberately kept out of the user's view by the tool, so the audience
  // filter holds even on the error path: falling back to assistant-only text
  // here would leak content the user was never meant to see. Backends that
  // want a specific message must supply user-visible error text.
  return 'The tool reported that it could not complete the request.';
}

/**
 * What the agent is told of a page the person has not allowed its model to read yet
 * (`SITE_NOT_ALLOWED` in `agents/panel_context.rs`, `closedSentence` in
 * `browser/agent/driver.ts`), from the side panel's tools and from the browser's.
 */
const SITE_NOT_ALLOWED =
  /^(?:Biorouter Browser could not do that: )?The person has not allowed this site for this chat's model yet\./;

/** A completed refusal records the access at call time. */
function wasBlockedBySiteAccess(toolName: string, error: string | null | undefined): boolean {
  return (
    !!error &&
    ['workspace', 'browser'].includes(parseToolName(toolName).extension) &&
    SITE_NOT_ALLOWED.test(personFacingToolError(plainToolFailureText(error)))
  );
}

/** Text content that holds nothing to read, and nothing else beside it. */
function isBlankTextResult(content: Content): boolean {
  const record = content as Record<string, unknown>;
  return (
    typeof record.text === 'string' &&
    record.text.trim() === '' &&
    !('data' in record) &&
    !('resource' in record)
  );
}

function isEmbeddedResource(content: Content): content is EmbeddedResource {
  return 'resource' in content && !!content.resource && typeof content.resource === 'object';
}

interface ToolCallRenderBoundaryProps {
  children: React.ReactNode;
  resetValue: unknown;
}

class ToolCallRenderBoundary extends React.Component<
  ToolCallRenderBoundaryProps,
  { error: Error | null }
> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidUpdate(previousProps: ToolCallRenderBoundaryProps) {
    if (this.state.error && previousProps.resetValue !== this.props.resetValue) {
      this.setState({ error: null });
    }
  }

  render() {
    if (!this.state.error) return this.props.children;

    // An error row, not a toast surface in the transcript: the line says what
    // failed and that the chat goes on; the technical text waits in the well.
    return (
      <div role="alert" className="w-full min-w-0">
        <TranscriptRow
          icon={AlertTriangle}
          tone="danger"
          label={TOOL_ROW_COPY.renderFailed}
          meta={`· ${TOOL_ROW_COPY.renderFailedMessage}`}
        >
          <TranscriptRowSection label={TOOL_ROW_COPY.details}>
            <pre className="whitespace-pre-wrap break-words font-mono text-code text-text-muted [overflow-wrap:anywhere]">
              {this.state.error.message}
            </pre>
          </TranscriptRowSection>
        </TranscriptRow>
      </div>
    );
  }
}

export default function ToolCallWithResponse(props: ToolCallWithResponseProps) {
  return (
    <ToolCallRenderBoundary resetValue={props.toolResponse ?? props.toolRequest}>
      <ToolCallWithResponseContent {...props} />
    </ToolCallRenderBoundary>
  );
}

/**
 * The call a request carries. The server serializes `ToolResult<T>` as
 * `{ status: "success", value: T }` or `{ status: "error", error }`, and older
 * producers send the call unwrapped, so both shapes are read.
 */
function toolCallOf(
  toolRequest: ToolRequestMessageContent
): { name: string; arguments: Record<string, unknown> } | null {
  const toolCallData = toolRequest.toolCall as Record<string, unknown>;
  const toolCall =
    toolCallData?.status === 'success'
      ? (toolCallData.value as { name: string; arguments: Record<string, unknown> })
      : (toolCallData as { name: string; arguments: Record<string, unknown> });
  return toolCall && toolCall.name ? toolCall : null;
}

/** A call that only looked around: read a file, listed a folder, searched. */
export type ExploreKind = 'read' | 'list' | 'search';

/**
 * Whether this call may fold into an "Explored" row with its neighbours (D18),
 * and as what. `null` keeps the call on its own line, and these always do:
 *
 * - anything that is not a built-in read, list or search (the WS-ICONS ladder
 *   decides, so an external `acme__read_file` draws the Puzzle and stays out);
 * - a failed call, and one the turn stopped before it answered: a failure is
 *   a state the person must see without opening anything (principle 2);
 * - a call a coding agent ran in its own sandbox: its "not gated by Biorouter"
 *   marker is a security fact and stays on the row;
 * - a call whose result is an artifact, whose card must stay in view.
 */
export function exploreStepOf(
  toolRequest: ToolRequestMessageContent,
  toolResponse: ToolResponseMessageContent | undefined,
  turnActive: boolean
): { kind: ExploreKind; running: boolean } | null {
  const toolCall = toolCallOf(toolRequest);
  if (!toolCall) return null;
  const kind = toolGlyphFor(toolCall.name, toolCall.arguments).kind;
  if (kind !== 'read' && kind !== 'list' && kind !== 'search') return null;
  if (providerExecutionOf(toolRequest, toolResponse) === 'child') return null;
  if (!toolResponse) return turnActive ? { kind, running: true } : null;
  if (getToolResultError(toolResponse.toolResult)) return null;
  const carriesArtifact = getToolResultContent(toolResponse.toolResult).some(
    (content) =>
      isEmbeddedResource(content) && isUIResource({ ...content, type: 'resource' as const })
  );
  return carriesArtifact ? null : { kind, running: false };
}

/** A page is drawn in the answer, or has its card there. Its encoded text is nothing to read. */
const isPage = ({ mimeType }: EmbeddedResource['resource']) =>
  /^text\/html\b/i.test(mimeType ?? '');
const isDrawnBelow = (resource: EmbeddedResource['resource']) =>
  isPage(resource) || reservedResource(resource);

/** Who made a page, when it was not Biorouter. */
function pageMaker(toolName: string): string | undefined {
  const [extension, tool] = toolName.split('__');
  return tool && !isOwnFigure(toolName) ? extensionDisplayName(extension) : undefined;
}

function ToolCallWithResponseContent({
  allowA2UI = false,
  sessionId,
  onA2UIPrompt,
  isCancelledMessage,
  toolRequest,
  toolResponse,
  notifications,
  isStreamingMessage,
  turnActive = false,
  liveChat = false,
  onOpenArtifact,
  workingDir,
}: ToolCallWithResponseProps) {
  const toolCall = toolCallOf(toolRequest);
  const toolName = toolCall?.name ?? '';
  const toolResult = toolResponse?.toolResult;
  // A page can be several hundred kilobytes, so it is read once and not with every word that streams.
  const { contents, pages } = React.useMemo(() => {
    const contents = getToolResultContent(toolResult);
    return { contents, pages: inlinePages(toolName, toolRequest.id, contents) };
  }, [toolResult, toolName, toolRequest.id]);
  if (!toolCall) {
    return null;
  }

  const resources = contents.filter(isEmbeddedResource);
  const providerExecution = providerExecutionOf(toolRequest, toolResponse);
  const surface =
    allowA2UI &&
    toolResponse &&
    typeof toolRequest.id === 'string' &&
    toolRequest.id.trim() &&
    typeof toolCall.name === 'string' &&
    toolRequest.id === toolResponse.id &&
    [toolRequest.toolCall, toolResponse.toolResult].every((part) => {
      const value = recordOf(part);
      return value && (!('status' in value) || value.status === 'success');
    }) &&
    !isCancelledMessage &&
    providerExecution !== 'child' &&
    !getToolResultError(toolResponse.toolResult)
      ? selectToolSurface(toolCall.name, resources)
      : null;

  const page = surface?.figure && pages.get(surface.figure);
  const prompt = liveChat ? onA2UIPrompt : undefined;

  const writtenFiles = fileArtifactPathsFromSuccessfulToolCall(
    toolCall.name,
    toolCall.arguments,
    workingDir,
    toolResponse?.toolResult,
    toolRequest.metadata,
    toolResponse?.metadata
  );

  return (
    <>
      {/* No `overflow-hidden` here: it clipped the row's focus edge. Overflow
          is handled inside the well, where long output scrolls. */}
      <div className="w-full min-w-0">
        <ToolCallView
          {...{
            isCancelledMessage,
            sessionId,
            toolRequestId: toolRequest.id,
            toolCall,
            toolResponse,
            providerExecution,
            notifications,
            isStreamingMessage,
            turnActive,
            liveChat,
            onOpenArtifact,
            workingDir,
          }}
        />
      </div>
      {writtenFiles.map((path) => {
        const title = basenameFromPath(path);
        return (
          <div key={path} className="mt-2">
            <button
              type="button"
              className="br-artifact-card"
              aria-label={ARTIFACT_CARD_COPY.openLabel(path, false)}
              onClick={() => onOpenArtifact({ kind: 'file', title, path })}
            >
              <span className="br-artifact-card-tile" aria-hidden="true">
                <FileText />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-label text-text-default">{title}</span>
                <span className="block truncate text-supporting text-text-muted">{path}</span>
              </span>
            </button>
          </div>
        );
      })}
      {surface && !page && (
        <div className="mt-2">
          <A2UIResource
            key={JSON.stringify([sessionId, toolRequest.id, surface.uri])}
            source={surface.source}
            asks={surface.asks}
            onPrompt={prompt}
            viewKey={`${toolRequest.id}/0`}
            onOpenArtifact={onOpenArtifact}
          />
        </div>
      )}
      {resources.map((content, index) => {
        if (reservedResource(content.resource)) return null;
        const resourceContent = { ...content, type: 'resource' as const };
        if (!/^file:/i.test(content.resource.uri) && !isUIResource(resourceContent)) return null;
        const inline = pages.get(content);
        if (inline)
          return (
            <InlineFigure
              key={JSON.stringify([sessionId, inline.key, index])}
              source={inline}
              callId={toolRequest.id}
              sessionId={sessionId}
              surface={inline === page ? surface?.source : undefined}
              from={pageMaker(toolCall.name)}
              onPrompt={prompt}
              onOpenArtifact={onOpenArtifact}
            />
          );
        return (
          <div key={index} className="mt-2">
            <MCPUIResourceRenderer content={resourceContent} onOpenArtifact={onOpenArtifact} />
          </div>
        );
      })}
    </>
  );
}

interface ToolCallViewProps {
  isCancelledMessage: boolean;
  /**
   * Issue #56 DR-26 / Task 57: the chat a cross-institutional acceptance would
   * be keyed on. Absent on read-only surfaces that render a transcript with no
   * live session, where there is nothing to accept against.
   */
  sessionId?: string;
  toolRequestId: string;
  toolCall: {
    name: string;
    arguments: Record<string, unknown>;
  };
  toolResponse?: ToolResponseMessageContent;
  notifications?: NotificationEvent[];
  /**
   * Retained for callers, but deliberately NOT read when deriving status: "this
   * message is currently last" is exactly the signal that used to paint pending
   * tool calls green. Use `turnActive` instead.
   */
  isStreamingMessage?: boolean;
  turnActive?: boolean;
  /**
   * Set only for a MIRRORED call — one a coding-agent provider replayed after
   * its child had already run it. `null` for every ordinary provider, and
   * `'bridged'` renders exactly as `null` does by design (see
   * {@link ProviderExecution}).
   */
  providerExecution?: ProviderExecution | null;
  /** See {@link ToolCallWithResponseProps.liveChat}. */
  liveChat?: boolean;
  onOpenArtifact: (artifact: ArtifactSource) => void;
  workingDir?: string;
}

interface Progress {
  progress: number;
  progressToken: string;
  total?: number;
  message?: string;
  _meta?: unknown;
}

export type ToolCallSummaryInput = {
  name: string;
  arguments?: Record<string, unknown>;
};

const MAX_SUMMARY_VALUE_LENGTH = 96;

/**
 * Title Case, for the one place a row names something by its own name: an
 * extension or a skill ("Installing Spoke Agent v0.4.1"). A tool's action never
 * reads this way; it goes through `toolActionPhrase` and `toolNamePhrase`.
 */
const humanize = toolIdentifierToTitleCase;

const stringifySummaryValue = (value: unknown): string => {
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (value === null || value === undefined) return '';
  return JSON.stringify(value);
};

/**
 * A name (a path, an id, a file) bounded by keeping both ends. Counted and cut
 * by character, not UTF-16 unit, so an emoji is never split into a lone half.
 */
const compactValue = (value: unknown, maxLength = MAX_SUMMARY_VALUE_LENGTH): string => {
  const text = stringifySummaryValue(value).replace(/\s+/g, ' ').trim();
  const characters = Array.from(text);
  if (characters.length <= maxLength) return text;
  const keep = Math.max(12, Math.floor((maxLength - 1) / 2));
  return `${characters.slice(0, keep).join('')}…${characters.slice(-keep).join('')}`;
};

/** Longest query or command a row carries; past it the text is cut at its end. */
const MAX_LINE_VALUE_LENGTH = 160;

/**
 * Words a row reads left to right: a query, a command, a to-do item. It is cut
 * once, at its end, and only past a length no row shows, so the row's own CSS
 * ellipsis is the one a person sees. Cutting its middle as well put two
 * ellipses on one line ("COUNT(*) AS…BY sample_type ORDER BY n …", V2-R2-5),
 * and cut a to-do item at 96 characters in a row with room for the rest
 * (V2-R3-2). A single token (a path, a name) keeps both ends, as
 * {@link compactValue} does.
 */
const lineValue = (value: unknown): string => {
  const text = stringifySummaryValue(value).replace(/\s+/g, ' ').trim();
  if (!/\s/.test(text)) return compactValue(text);
  const characters = Array.from(text);
  if (characters.length <= MAX_LINE_VALUE_LENGTH) return text;
  return `${characters
    .slice(0, MAX_LINE_VALUE_LENGTH - 1)
    .join('')
    .trimEnd()}…`;
};

/** A step whose description says nothing ("Step 1 of 3", "Update #2") is named by its tool. */
const isPlaceholderStep = (text: string): boolean =>
  text === 'No description was provided.' ||
  /^(?:tool(?: call)?|step|update|updating|task|operation)(?:\s+(?:tool(?: call)?|step|update|updating|task|operation))?\s*(?:(?:number|no\.?)\s*)?#?\s*\d+(?:\s+of\s+\d+)?[.!]?$/i.test(
    text
  );

const toolGraphNodeLabel = ({ tool, description }: ToolGraphNode): string => {
  const text = description.replace(/\s+/g, ' ').trim();
  return isPlaceholderStep(text) ? sentenceStart(toolNamePhrase(tool)) : text;
};

/**
 * A coordinated script as the work its plan names: its first step, and its
 * last after an arrow, in the model's own words ("Listing KBs → active KB").
 * The first step leads with a verb the row's state conjugates, so a finished
 * script reads "Listed KBs → active KB" and a failed one "Failed to list KBs →
 * active KB", the way every other row reads (V2-R2-4). Models write steps as
 * imperatives, so the step's own verb is that verb ({@link stepActionPhrase}):
 * a "Running " put in front of one read "Ran run ls -la". A step named only by
 * its tool runs that tool ("Running Application Drafter build app").
 */
const summarizeToolGraph = (graph: ToolGraphNode[]): string => {
  const steps = graph.map((node) => {
    const text = node.description.replace(/\s+/g, ' ').trim();
    return isPlaceholderStep(text)
      ? {
          lead: toolActionPhrase(toolNameWords(node.tool)),
          tail: inSentence(sentenceStart(toolNamePhrase(node.tool))),
        }
      : { lead: stepActionPhrase(text), tail: inSentence(text) };
  });
  // The same step written twice names one action.
  const actions = [...new Map(steps.map((step) => [step.tail, step])).values()];
  const shorten = (text: string, limit: number): string => {
    const characters = Array.from(text);
    return characters.length <= limit ? text : `${characters.slice(0, limit - 1).join('')}…`;
  };
  if (actions.length === 1) return shorten(actions[0].lead, MAX_SUMMARY_VALUE_LENGTH);
  const actionLimit = Math.floor((MAX_SUMMARY_VALUE_LENGTH - 3) / 2);
  return `${shorten(actions[0].lead, actionLimit)} → ${shorten(
    actions[actions.length - 1].tail,
    actionLimit
  )}`;
};

/** A web address as a row names it: the host and the path ("ucsf.edu/people"). */
const urlLabel = (text: string): string | null => {
  if (!/^https?:\/\//i.test(text)) return null;
  try {
    const url = new URL(text);
    const path = url.pathname.replace(/\/+$/, '');
    return compactValue(`${url.host.replace(/^www\./, '')}${path}`, 48);
  } catch {
    return null;
  }
};

const basename = (value: unknown): string => {
  const url = typeof value === 'string' ? urlLabel(value.trim()) : null;
  if (url) return url;
  const text = compactValue(value);
  const parts = text.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || text;
};

const firstPresent = (args: Record<string, unknown>, keys: string[]): unknown => {
  for (const key of keys) {
    if (args[key] !== undefined && args[key] !== null && args[key] !== '') {
      return args[key];
    }
  }
  return undefined;
};

/** Longest task snippet a delegation label carries before it is elided. */
const MAX_DELEGATION_LABEL = 64;

/** The opening sentence of `text`, trimmed to a label-sized snippet. */
const headline = (text: string): string => {
  const firstSentence = text.split(/(?<=[.!?])\s/)[0] ?? text;
  // A very short leading fragment ("Do this.") says less than the whole
  // instruction would, so fall back to the full text in that case.
  const candidate = firstSentence.length >= 12 ? firstSentence : text;
  if (candidate.length <= MAX_DELEGATION_LABEL) return candidate;
  return `${candidate.slice(0, MAX_DELEGATION_LABEL - 1).trimEnd()}…`;
};

/**
 * A label for a `subagent` call that names THIS delegation.
 *
 * Every subagent call carries the same argument *keys*, so the generic
 * "<Tool> with <keys>" fallback rendered each one as the byte-identical
 * "Subagent with instructions". Tool cards start collapsed, so a turn that fans
 * out to five subagents was five identical rows: the user could not tell which
 * result came from which without expanding all of them — the one thing a
 * transcript of delegated work has to get right.
 */
const summarizeDelegation = (args: Record<string, unknown>): string => {
  const workflow = compactValue(firstPresent(args, ['subworkflow']) ?? '');
  const instructions = stringifySummaryValue(firstPresent(args, ['instructions']) ?? '')
    .replace(/\s+/g, ' ')
    .trim();
  const task = instructions ? headline(instructions) : '';
  // The short role the parent gave (`role`, set with a phase plan) names the
  // delegate the way the chat summary's row does.
  const role = compactValue(firstPresent(args, ['role']) ?? '');
  if (workflow && task) return `Delegating ${workflow}: ${task}`;
  if (workflow) return `Delegating ${workflow}`;
  if (role && task) return `Delegating to ${role}: ${task}`;
  if (role) return `Delegating to ${role}`;
  if (task) return `Delegating: ${task}`;
  return 'Delegating to a subagent';
};

/**
 * A label for a `workspace_orchestrate` call, by its action. It only edits the
 * chat's phase plan; the subagents themselves run in the background and are
 * listed in the chat summary, so nothing here promises a tab.
 */
const summarizeOrchestration = (args: Record<string, unknown>): string => {
  const action = compactValue(firstPresent(args, ['action']) ?? '').toLowerCase();
  const phase = compactValue(firstPresent(args, ['phase']) ?? '');
  const title = compactValue(firstPresent(args, ['title']) ?? '');
  switch (action) {
    case 'plan':
      return title ? `Setting up phases: ${title}` : 'Setting up phases';
    case 'start':
      return phase ? `Starting phase ${phase}` : 'Starting a phase';
    case 'handoff':
      return phase ? `Writing the hand-off for ${phase}` : 'Writing a phase hand-off';
    case 'complete':
      return phase ? `Completing phase ${phase}` : 'Completing a phase';
    case 'read':
      return 'Reading the phase plan';
    default:
      return 'Updating the phase plan';
  }
};

/** A label for reading the side panel, or for a change to what it shows. */
const summarizePanelCall = (toolName: string, args: Record<string, unknown>): string => {
  if (toolName === 'workspace_read_panel') {
    return args.capture === true ? 'Capturing the side panel' : 'Reading the side panel';
  }
  const target = compactValue(args.target ?? '');
  switch (args.action) {
    case 'open':
      // An address, a file or a folder has a name to say. The id of a figure has none.
      return /[\\/.]/.test(target) && !target.startsWith('ui://')
        ? `Opening ${basename(target)} in the side panel`
        : 'Opening a tab in the side panel';
    case 'close':
      return 'Closing a side panel tab';
    case 'reload':
      return 'Reloading a side panel tab';
    default:
      return 'Showing a side panel tab';
  }
};

const summarizeSearchQuery = (value: unknown): string | null => {
  if (!value) return null;
  if (typeof value === 'string') return lineValue(value);
  if (Array.isArray(value)) {
    // A plain list of terms (e.g. search_modules' `terms: ["fetch", "http"]`)
    // reads best joined, not JSON-stringified.
    if (
      value.length > 0 &&
      value.every((item) => typeof item === 'string' || typeof item === 'number')
    ) {
      return lineValue(value.join(', '));
    }
    const first = value[0] as Record<string, unknown> | undefined;
    return first ? lineValue(first.q ?? first.query ?? first.search_query ?? value) : null;
  }
  if (typeof value === 'object') {
    const record = value as Record<string, unknown>;
    return lineValue(record.q ?? record.query ?? record.search_query ?? value);
  }
  return lineValue(value);
};

/** An argument as a row shows it: words cut at their end, a single token at its middle. */
const namedArgument = (args: Record<string, unknown>, keys: string[]): string | null => {
  const value = firstPresent(args, keys);
  return value === undefined ? null : lineValue(value);
};

const namedEntity = (args: Record<string, unknown>, keys: string[]): string | null => {
  const value = namedArgument(args, keys);
  if (!value || /\s/.test(value)) return value;
  const versioned = value.match(/^(.+?)[-_]v?(\d+\.\d+\.\d+(?:-[\w.-]+)?(?:\+[\w.-]+)?)$/);
  const name = versioned?.[1] ?? value;
  const label = humanize(
    name.replace(/^(spoke|playwright|codegraph|cdw|ucsfomop)agent$/i, '$1_agent')
  );
  return versioned ? `${label} v${versioned[2]}` : label;
};

const countNamedArguments = (args: Record<string, unknown>, key: string): number =>
  Array.isArray(args[key]) ? args[key].length : 0;

const todoTaskTitle = (args: Record<string, unknown>, toolResult: unknown): string | null => {
  const replacement = namedArgument(args, ['text']);
  if (replacement) return replacement;
  if (getToolResultError(toolResult)) return null;
  const id = String(args.id ?? '').replace(/^#/, '');
  for (const content of getToolResultContent(toolResult)) {
    const item = recordOf(content);
    if (item?.type !== 'text' || typeof item.text !== 'string') continue;
    try {
      const task = recordOf(recordOf(JSON.parse(item.text))?.task);
      if (task?.id === id && typeof task.text === 'string' && task.text.trim()) {
        return lineValue(task.text);
      }
    } catch {
      // Older transcripts contain a plain-text acknowledgement, without task details.
    }
  }
  return null;
};

const summarizeTodoCall = (
  toolName: string,
  args: Record<string, unknown>,
  toolResult: unknown,
  executedTitle?: string
): string | null => {
  if (toolName === 'plan_write') return 'Updating the work plan';
  if (toolName === 'todo_write') return 'Replacing the task list';
  if (toolName === 'todo_add') {
    const count = countNamedArguments(args, 'items');
    return count > 0 ? `Adding ${count} task${count === 1 ? '' : 's'}` : 'Adding tasks';
  }
  if (toolName === 'todo_expand') {
    const id = namedArgument(args, ['id']);
    const task = id ? `task ${id.startsWith('#') ? id : `#${id}`}` : 'a task';
    const count = countNamedArguments(args, 'items');
    return count > 0
      ? `Breaking ${task} into ${count} step${count === 1 ? '' : 's'}`
      : `Breaking ${task} into steps`;
  }
  if (toolName !== 'todo_update') return null;

  // `updates` changes several items in one call. A one-entry batch reads as
  // that entry, and its result carries the single-item `task` the title comes
  // from; a longer one is counted, by its one shared outcome when it has one.
  const batch = Array.isArray(args.updates)
    ? args.updates.filter((entry): entry is Record<string, unknown> => !!recordOf(entry))
    : [];
  const hasTopLevel = args.id !== undefined && args.id !== null;
  if (batch.length > 0) {
    const entries = hasTopLevel ? [args, ...batch] : batch;
    if (entries.length === 1) {
      return summarizeTodoCall(toolName, entries[0], toolResult, executedTitle);
    }
    return countedTodoUpdate(entries.map((entry) => namedArgument(entry, ['status'])));
  }

  const id = namedArgument(args, ['id']);
  const title = executedTitle ?? todoTaskTitle(args, toolResult);
  const task = title ? `“${title}”` : id ? `task ${id.startsWith('#') ? id : `#${id}`}` : 'a task';
  const status = namedArgument(args, ['status']);
  // The outcome is the verb, ahead of the item: a long item runs to the row's
  // end ellipsis, which would take a trailing "complete" or "blocked" with it.
  if (status === 'completed') return `Completing ${task}`;
  if (status === 'in_progress') return `Starting ${task}`;
  if (status === 'pending') return `Returning ${task} to pending`;
  if (status === 'blocked') return `Blocking ${task}`;
  if (namedArgument(args, ['text'])) return `Renaming ${task}`;
  return `Updating ${task}`;
};

const tasksPhrase = (count: number): string => `${count} task${count === 1 ? '' : 's'}`;

/** "Completing 3 tasks" when every entry shares an outcome, else "Updating 3 tasks". */
const countedTodoUpdate = (statuses: (string | null)[]): string => {
  const count = statuses.length;
  const shared = statuses.every((status) => status === statuses[0]) ? statuses[0] : null;
  if (shared === 'completed') return `Completing ${tasksPhrase(count)}`;
  if (shared === 'blocked') return `Blocking ${tasksPhrase(count)}`;
  if (shared === 'pending') return `Returning ${tasksPhrase(count)} to pending`;
  return `Updating ${tasksPhrase(count)}`;
};

/**
 * A nested batched `todo_update` whose result named several changed items:
 * the counted outcome ("Completing 2 tasks", counted from the arguments when
 * they survived the record's size cap) followed by the confirmed titles.
 */
const summarizeTodoBatch = (
  args: Record<string, unknown>,
  tasks: { id: string; title: string }[]
): string => {
  const batch = Array.isArray(args.updates)
    ? args.updates.filter((entry): entry is Record<string, unknown> => !!recordOf(entry))
    : [];
  const hasTopLevel = args.id !== undefined && args.id !== null;
  const entries = hasTopLevel ? [args, ...batch] : batch;
  const counted =
    entries.length > 0
      ? countedTodoUpdate(entries.map((entry) => namedArgument(entry, ['status'])))
      : `Updating ${tasksPhrase(tasks.length)}`;
  return `${counted}: ${tasks.map((task) => `“${lineValue(task.title)}”`).join(', ')}`;
};

const sidecarIdCount = (value: unknown): number =>
  Array.isArray(value)
    ? value.length
    : typeof value === 'number' || (typeof value === 'string' && value.trim())
      ? 1
      : 0;

/**
 * What the ride-along `todo` field of a real call asks of the checklist
 * ("Completing 2 tasks, adding 1 task"), or null when the call carries none.
 * The agent strips the field before the tool runs and applies it only once the
 * call succeeded (`apply_sidecar_after_success` in `agents/agent.rs`), so without
 * this a person would see the checklist move with no row saying why. The row
 * shows it through {@link todoSidecarMeta}, which knows how the call ended.
 */
export const summarizeTodoSidecar = (args: Record<string, unknown> | undefined): string | null => {
  let sidecar: unknown = args?.todo;
  if (typeof sidecar === 'string') {
    try {
      sidecar = JSON.parse(sidecar);
    } catch {
      return null;
    }
  }
  const fields = recordOf(sidecar);
  if (!fields || Array.isArray(fields)) return null;
  const done = sidecarIdCount(fields.done ?? fields.completed ?? fields.complete);
  const blocked = sidecarIdCount(fields.blocked);
  const added = Array.isArray(fields.add)
    ? fields.add.length
    : typeof fields.add === 'string' && fields.add.trim()
      ? 1
      : 0;
  const parts = [
    done > 0 ? `completing ${tasksPhrase(done)}` : null,
    blocked > 0 ? `blocking ${tasksPhrase(blocked)}` : null,
    added > 0 ? `adding ${tasksPhrase(added)}` : null,
    typeof fields.plan === 'string' ? 'updating the plan' : null,
  ].filter((part): part is string => part !== null);
  if (parts.length === 0) return null;
  const phrase = parts.join(', ');
  return phrase.charAt(0).toUpperCase() + phrase.slice(1);
};

/** The row's meta for a failed call whose `todo` field the agent therefore dropped. */
export const TODO_SIDECAR_NOT_APPLIED = 'Checklist not updated';

/**
 * The row's checklist meta, by how the call ended. A failed or refused call
 * leaves the checklist as it was (the agent tells the model the update was not
 * applied), so only a call that succeeded says what it did to the checklist, a
 * failed one says it was not updated, and one still running or stopped without
 * an answer says nothing about the checklist yet.
 */
export const todoSidecarMeta = (
  args: Record<string, unknown> | undefined,
  status: ToolLoadingStatus
): string | null => {
  const summary = summarizeTodoSidecar(args);
  if (!summary) return null;
  if (status === 'success') return summary;
  return status === 'error' ? TODO_SIDECAR_NOT_APPLIED : null;
};

const summarizeExtensionManagerCall = (
  toolName: string,
  args: Record<string, unknown>
): string | null => {
  const extension = namedEntity(args, ['extension_name', 'registry_id']);

  if (toolName === 'manage_extensions') {
    const action = namedArgument(args, ['action']);
    if (action === 'enable') return extension ? `Attaching ${extension}` : 'Attaching an extension';
    if (action === 'disable')
      return extension ? `Detaching ${extension}` : 'Detaching an extension';
    return extension ? `Managing ${extension}` : 'Managing extensions';
  }
  if (toolName === 'install_extension') {
    const label = extension ? `Installing ${extension}` : 'Installing an extension';
    return args.enable === false ? `${label} without attaching it` : label;
  }
  if (toolName === 'delete_extension_package') {
    // The count comes FIRST because the Rust side merges both arguments:
    // `preflight_delete_registry_ids` does `requested.insert(0, registry_id)`,
    // so a call carrying `registry_id` AND `registry_ids` deletes all of them.
    // Naming the singular as soon as it is present would report a three-package
    // delete as one. Same shape in `removeSkillPackage` below.
    const total =
      countNamedArguments(args, 'registry_ids') + (namedArgument(args, ['registry_id']) ? 1 : 0);
    if (total > 1) return `Removing ${total} extension packages`;
    if (extension) return `Removing extension package ${extension}`;
    return total === 1 ? 'Removing 1 extension package' : 'Removing an extension package';
  }
  if (toolName === 'remove_extension') {
    // Same count-first shape as its marketplace sibling above:
    // `preflight_delete_identifiers` is literally the same function, so a call
    // carrying `extension_name` AND `extension_names` removes all of them.
    const total =
      countNamedArguments(args, 'extension_names') +
      (namedArgument(args, ['extension_name']) ? 1 : 0);
    if (total > 1) return `Removing ${total} extensions`;
    if (extension) return `Removing extension ${extension}`;
    return total === 1 ? 'Removing 1 extension' : 'Removing an extension';
  }
  // One tool now, and the summary reads off the ARGUMENT rather than the name:
  // browsing is this call with no query. The retired name stays in the match
  // because persisted transcripts still hold calls made under it.
  if (
    toolName === 'search_marketplace_extensions' ||
    toolName === 'browse_marketplace_extensions'
  ) {
    const query = namedArgument(args, ['query']);
    return query ? `Searching extensions for ${query}` : 'Browsing available extensions';
  }
  if (toolName === 'search_available_extensions')
    return 'Listing extensions available to this chat';
  return null;
};

const summarizeSkillsCall = (toolName: string, args: Record<string, unknown>): string | null => {
  const skill = namedEntity(args, ['name', 'registry_id']);

  // `setSkillEnabled` carries the verb in `enabled`; the retired pair carried it
  // in the name, and persisted transcripts still hold both.
  if (
    toolName === 'setSkillEnabled' ||
    toolName === 'hotLoadSkill' ||
    toolName === 'hotUnloadSkill'
  ) {
    const enabling = toolName === 'hotLoadSkill' || args?.enabled === true;
    if (enabling)
      return skill ? `Loading skill ${skill} into this chat` : 'Loading a skill into this chat';
    return skill ? `Unloading skill ${skill} from this chat` : 'Unloading a skill from this chat';
  }
  if (toolName === 'searchMarketplaceSkills' || toolName === 'browseMarketplaceSkills') {
    const query = namedArgument(args, ['query']);
    return query ? `Searching skills for ${query}` : 'Browsing available skills';
  }
  if (toolName === 'installMarketplaceSkill') {
    const label = skill ? `skill ${skill}` : 'a skill';
    return args.dry_run === true ? `Previewing installation of ${label}` : `Installing ${label}`;
  }
  if (toolName === 'importSkillPackage') {
    const source = namedArgument(args, ['file_path', 'url']);
    const label = source ? `skill package ${basename(source)}` : 'a skill package';
    return args.dry_run === true ? `Previewing installation of ${label}` : `Installing ${label}`;
  }
  // BAAM skill updates (docs/extensions/skill-updates.md).
  if (toolName === 'checkSkillUpdates') {
    return args.refresh === true
      ? 'Checking BAAM for skill updates'
      : 'Reading skill update status';
  }
  if (toolName === 'updateSkills') {
    const count = countNamedArguments(args, 'ids');
    const only = count === 1 && Array.isArray(args.ids) ? lineValue(args.ids[0]) : null;
    const target = only ? `skill ${only}` : count > 1 ? `${count} skills` : 'waiting skills';
    switch (args.action) {
      case 'switch':
        return `Switching ${target} to ${only ? 'its replacement' : 'their replacements'}`;
      case 'stop':
        return `Stopping automatic updates for ${target}`;
      case 'resume':
        return `Resuming automatic updates for ${target}`;
      case 'restore':
        return `Restoring the previous version of ${target}`;
      default:
        return `Updating ${target}`;
    }
  }
  if (toolName === 'removeSkillPackage') {
    // `preflight_removal_targets` merges `name` into `names` the same way
    // `delete_extension_package` merges its pair, so the count leads here too.
    const total = countNamedArguments(args, 'names') + (namedArgument(args, ['name']) ? 1 : 0);
    if (total > 1) return `Removing ${total} skill packages`;
    if (skill) return `Removing skill package ${skill}`;
    return total === 1 ? 'Removing 1 skill package' : 'Removing a skill package';
  }
  return null;
};

/** The first JSON object a tool's text result carries, or null. */
const resultRecord = (toolResult: unknown): Record<string, unknown> | null => {
  for (const content of getToolResultContent(toolResult)) {
    const item = recordOf(content);
    if (item?.type !== 'text' || typeof item.text !== 'string') continue;
    try {
      const parsed = recordOf(JSON.parse(item.text));
      if (parsed) return parsed;
    } catch {
      // A plain-text result (a refusal sentence) names nothing to read from.
    }
  }
  return null;
};

/** A Crew member chose this name: hidden characters out, one line, bounded. */
const crewLabel = (value: unknown): string | null => {
  if (typeof value !== 'string') return null;
  return compactValue(stripHiddenCharacters(value), 64) || null;
};

const textOf = (value: unknown): string | null =>
  typeof value === 'string' && value ? value : null;

/** `#name` for a channel ID, from the names a message result carries beside its messages. */
const crewChannel = (result: Record<string, unknown> | null, channelId: unknown): string | null => {
  const names = recordOf(result?.channel_names);
  const id = textOf(channelId);
  const name =
    names && id && Object.prototype.hasOwnProperty.call(names, id) ? crewLabel(names[id]) : null;
  return name ? `#${name.replace(/^#+/, '')}` : null;
};

/** The one channel a result names, when it names exactly one. */
const onlyCrewChannel = (result: Record<string, unknown> | null): string | null => {
  const names = recordOf(result?.channel_names);
  const ids = names ? Object.keys(names) : [];
  return ids.length === 1 ? crewChannel(result, ids[0]) : null;
};

/** A path on the workspace's server, as a row names it: its last segment, visible. */
const serverFile = (value: unknown): string | null => {
  const path = textOf(value);
  return path ? basename(stripHiddenCharacters(path)) || null : null;
};

/**
 * A Crew tool call as the action it is (AG-F10). `crew__request` is one tool whose `method`
 * says what it does and whose target sits inside `params`, so the generic chain read it as "Ran
 * Request · Method: blob.read", and would have shown a `connection_id` as a raw ID. The file
 * and channel names come from the result when it carries them; no ID is ever shown.
 */
const summarizeCrewCall = (
  toolName: string,
  args: Record<string, unknown>,
  toolResult: unknown
): string => {
  if (toolName === 'connections') return 'Checking this chat’s Crew access';
  if (toolName === 'read' || toolName === 'change') {
    return summarizePersonCall(toolName, args, resultRecord(toolResult));
  }
  if (toolName !== 'request') return 'Using Crew';
  const params = recordOf(args.params) ?? {};
  const result = resultRecord(toolResult);
  switch (args.method) {
    case 'messages.history': {
      const channel = crewChannel(result, params.channel_id) ?? onlyCrewChannel(result);
      return channel ? `Reading ${channel}` : 'Reading channel messages';
    }
    case 'messages.search': {
      const channel =
        crewChannel(result, params.channel_id) ?? onlyCrewChannel(result) ?? 'channel messages';
      const query = summarizeSearchQuery(textOf(params.query));
      return query ? `Searching ${channel} for ${query}` : `Searching ${channel}`;
    }
    case 'context.manifest': {
      const sources = Array.isArray(result?.source_channels) ? result.source_channels : [];
      const channel = sources.length === 1 ? crewChannel(result, sources[0]) : null;
      if (channel) return `Reading ${channel}`;
      return sources.length > 1
        ? `Reading recent messages from ${sources.length} channels`
        : 'Reading recent channel messages';
    }
    case 'blob.read': {
      const name = crewLabel(recordOf(result?.blob)?.name);
      return name ? `Reading ${name}` : 'Reading a shared file';
    }
    case 'blob.status': {
      const name = crewLabel(result?.name);
      return name ? `Checking ${name}` : 'Checking a shared file';
    }
    case 'run.project':
      return 'Posting an update to the channel';
    case 'remote.list': {
      const folder = serverFile(params.path);
      return folder ? `Listing ${folder} on the server` : 'Listing files on the server';
    }
    case 'remote.read': {
      const file = serverFile(params.path);
      return file ? `Reading ${file} on the server` : 'Reading a file on the server';
    }
    case 'remote.write': {
      const file = serverFile(params.path);
      return file ? `Writing ${file} on the server` : 'Writing a file on the server';
    }
    case 'remote.hash': {
      const file = serverFile(params.path);
      return file ? `Checking ${file} on the server` : 'Checking a file on the server';
    }
    case 'remote.execute': {
      const program = Array.isArray(params.argv) ? serverFile(params.argv[0]) : null;
      return program ? `Running ${program} on the server` : 'Running a command on the server';
    }
    case 'remote.job_status':
      return 'Checking a job on the server';
    case 'remote.cancel':
      return 'Stopping a job on the server';
    case 'remote.attach': {
      const file = serverFile(params.path);
      return file ? `Sharing ${file} to the channel` : 'Sharing a server file to the channel';
    }
    default:
      return 'Using Crew';
  }
};

/**
 * What a person-tool row names (WI-16): what the call typed, as a row shows a name (hidden
 * characters out, one line, bounded) and never an ID; a name the daemon's answer carries (a
 * channel's stored name) comes first.
 */
interface CrewRowNames {
  /** `#methods`, or `#methods in analysis-lab` for a channel typed with its team. */
  channel: string | null;
  team: string | null;
  member: string | null;
  /** The name a create or a rename gives, the answer's first. */
  name: string | null;
  params: Record<string, unknown>;
  result: Record<string, unknown> | null;
}

/** A name as a row shows it, or null for nothing, an ID or a machine string. */
const crewTypedName = (value: unknown): string | null => {
  const name = crewLabel(value);
  return name && !MACHINE_VALUE.test(name) ? name : null;
};

/** `#methods`, or `#methods in analysis-lab` for `analysis-lab/methods`. */
const crewTypedChannel = (value: unknown): string | null => {
  const name = crewTypedName(value);
  if (!name) return null;
  const slash = name.indexOf('/');
  const channel = `#${(slash >= 0 ? name.slice(slash + 1) : name).replace(/^#+/, '')}`;
  return slash > 0 ? `${channel} in ${name.slice(0, slash)}` : channel;
};

/** "Posting in #general": each `crew__change` action as what it does, by the names it typed. */
const CREW_CHANGE_ROWS: Readonly<Record<string, (names: CrewRowNames) => string>> = {
  send: ({ channel }) => (channel ? `Posting in ${channel}` : 'Posting a message'),
  files_share: ({ channel, params }) => {
    const file = serverFile(params.path);
    if (file && channel) return `Sharing ${file} in ${channel}`;
    return file ? `Sharing ${file}` : 'Sharing a file';
  },
  files_reference: ({ channel, params }) => {
    const file = serverFile(params.path);
    if (file && channel) return `Posting ${file} from the server in ${channel}`;
    return 'Posting a file from the server';
  },
  files_download: ({ params, result }) => {
    const file = crewLabel(result?.name) ?? crewTypedName(params.file);
    return file ? `Downloading ${basename(file)}` : 'Downloading a shared file';
  },
  tasks_ask: ({ channel }) => (channel ? `Starting a task in ${channel}` : 'Starting a task'),
  tasks_cancel: () => 'Stopping a task',
  channels_create: ({ team, name }) => {
    const channel = crewTypedChannel(name);
    if (!channel) return 'Creating a channel';
    return team ? `Creating ${channel} in ${team}` : `Creating ${channel}`;
  },
  channels_rename: ({ channel, name }) => {
    const renamed = crewTypedChannel(name);
    if (channel && renamed) return `Renaming ${channel} to ${renamed}`;
    return channel ? `Renaming ${channel}` : 'Renaming a channel';
  },
  channels_archive: ({ channel }) => `Marking ${channel ?? 'a channel'} archived`,
  channels_join: ({ channel }) => `Adding you to ${channel ?? 'a channel'}`,
  channels_delete: ({ channel }) => `Deleting ${channel ?? 'a channel'}`,
  channels_read: ({ channel }) => `Marking ${channel ?? 'a channel'} read`,
  teams_create: ({ name }) => (name ? `Creating the team ${name}` : 'Creating a team'),
  teams_rename: ({ team, name }) => {
    if (team && name) return `Renaming the team ${team} to ${name}`;
    return team ? `Renaming the team ${team}` : 'Renaming a team';
  },
  teams_join: ({ team }) => (team ? `Adding you to the team ${team}` : 'Adding you to a team'),
  teams_delete: ({ team }) => (team ? `Deleting the team ${team}` : 'Deleting a team'),
  members_add: ({ member, team, params }) => {
    const channels = Array.isArray(params.channels) ? params.channels : [];
    const where = team
      ? `the team ${team}`
      : channels.length === 1
        ? crewTypedChannel(channels[0])
        : channels.length > 1
          ? `${channels.length} channels`
          : null;
    if (member && where) return `Adding ${member} to ${where}`;
    return member ? `Adding ${member}` : 'Adding a member';
  },
  invites_send: ({ member, channel, team }) => {
    const where = channel ?? (team ? `the team ${team}` : null);
    if (!member) return 'Sending an invitation';
    return where
      ? `Sending ${member} an invitation to ${where}`
      : `Sending ${member} an invitation`;
  },
  invites_accept: ({ params }) => {
    const typed = crewTypedName(params.invitation);
    const what = typed?.startsWith('#') || typed?.includes('/') ? crewTypedChannel(typed) : typed;
    return what ? `Using your invitation to ${what}` : 'Using your invitation';
  },
  ownership_offer: ({ channel, params }) => {
    const successor = crewTypedName(params.successor);
    if (successor && channel) return `Sending ${successor} an offer to own ${channel}`;
    return 'Sending an offer of ownership';
  },
  ownership_accept: ({ channel }) =>
    channel ? `Setting you as the owner of ${channel}` : 'Setting you as a channel’s owner',
  remove_member: ({ member, channel }) => {
    if (member && channel) return `Removing ${member} from ${channel}`;
    return member ? `Removing ${member}` : 'Removing a member';
  },
};

/** "Reading #general": each `crew__read` action a row is often seen for, by what it typed. */
const CREW_READ_ROWS: Readonly<Record<string, (names: CrewRowNames) => string>> = {
  history: ({ channel }) => `Reading ${channel ?? 'channel messages'}`,
  search: ({ channel, params }) => {
    const query = summarizeSearchQuery(textOf(params.query));
    const where = channel ?? 'Crew';
    return query ? `Searching ${where} for ${query}` : `Searching ${where}`;
  },
  status: () => 'Checking Crew',
  describe: () => 'Checking a Crew action',
  channels_list: () => 'Listing channels',
  teams_list: () => 'Listing teams',
  members: () => 'Listing members',
  files_list: ({ channel }) => (channel ? `Listing files in ${channel}` : 'Listing shared files'),
  tasks_list: () => 'Listing tasks',
  tasks_watch: () => 'Watching a task',
  context_show: () => 'Reading the workspace context',
};

/** A `crew__read` or `crew__change` call as the action it is (WI-16). No ID is ever shown. */
const summarizePersonCall = (
  toolName: 'read' | 'change',
  args: Record<string, unknown>,
  result: Record<string, unknown> | null
): string => {
  const action = textOf(args.action);
  const rows = toolName === 'change' ? CREW_CHANGE_ROWS : CREW_READ_ROWS;
  const row = action && Object.prototype.hasOwnProperty.call(rows, action) ? rows[action] : null;
  if (!row) return toolName === 'change' ? 'Using Crew' : 'Reading Crew';
  const params = recordOf(args.params) ?? {};
  return row({
    channel: crewTypedChannel(params.channel),
    team: crewTypedName(params.team),
    member: crewTypedName(params.member),
    name: crewTypedName(result?.name) ?? crewTypedName(params.name),
    params,
    result,
  });
};

/** Changes whose answer names a connection that is gone once they ran. */
const CREW_CHANGES_THAT_REMOVE_A_CONNECTION = new Set(['connections_remove', 'workspace_delete']);

/** The connection a change's answer names: its own, or a saved connection's or setup job's. */
const answeredConnection = (result: Record<string, unknown>): string | null => {
  for (const value of [
    result.connection_id,
    recordOf(result.connection)?.id,
    recordOf(result.outcome)?.connection_id,
  ]) {
    if (isCrewRouteId(value)) return value;
  }
  return null;
};

/**
 * Where a finished `crew__change` row's "Open in Crew" goes (WI-16): built from the IDs the
 * daemon's answer carries and nothing else, never from what the call typed, and only IDs of the
 * daemon's shape (`isCrewRouteId`). The channel the change went to, and in it the message it
 * posted or the task it started; a deletion opens the workspace, not what it removed. `null`
 * when the answer names no connection, or one the change removed.
 */
export function crewChangeTarget(
  action: unknown,
  result: Record<string, unknown> | null
): CrewSelectTarget | null {
  if (!result || typeof action !== 'string') return null;
  if (CREW_CHANGES_THAT_REMOVE_A_CONNECTION.has(action)) return null;
  const connectionId = answeredConnection(result);
  if (!connectionId) return null;
  if (result.deleted === true) return { connectionId };
  const channelId = isCrewRouteId(result.channel_id)
    ? result.channel_id
    : action === 'teams_create' && isCrewRouteId(result.general_channel_id)
      ? result.general_channel_id
      : null;
  if (!channelId) return { connectionId };
  const target: CrewSelectTarget = { connectionId, channelId };
  if (isCrewRouteId(result.message_id)) target.messageId = result.message_id;
  if (isCrewRouteId(result.run_id)) target.runId = result.run_id;
  return target;
}

/** The task's own chat a `tasks_ask` answer names, for "Open task chat", or `null`. */
export function crewTaskChat(
  action: unknown,
  result: Record<string, unknown> | null
): string | null {
  if (action !== 'tasks_ask' || !result) return null;
  return isCrewRouteId(result.session_id) ? result.session_id : null;
}

const CREW_ROW_COPY = {
  openInCrew: 'Open in Crew',
  openTaskChat: 'Open task chat',
} as const;

/**
 * "Open in Crew" and "Open task chat" beside a finished `crew__change` row (WI-16), as the
 * timeline's task row opens its chat. Each is a person's click: "Open in Crew" selects where the
 * change went (`crewSelectRouteState`, minted on the click) and connects nothing.
 */
function CrewChangeLinks({
  target,
  taskChat,
}: {
  target: CrewSelectTarget | null;
  taskChat: string | null;
}) {
  const navigate = useNavigate();
  const openInCrew = () => {
    const state = target ? crewSelectRouteState(target) : null;
    if (state) navigate('/crew', { state });
  };
  const openTaskChat = () => {
    if (taskChat) navigate(`/pair?resumeSessionId=${encodeURIComponent(taskChat)}`);
  };
  return (
    <span className="flex shrink-0 items-center gap-1" data-testid="crew-change-links">
      {target && (
        <Button type="button" variant="ghost" size="xs" onClick={openInCrew}>
          {CREW_ROW_COPY.openInCrew}
        </Button>
      )}
      {taskChat && (
        <Button type="button" variant="ghost" size="xs" onClick={openTaskChat}>
          {CREW_ROW_COPY.openTaskChat}
        </Button>
      )}
    </span>
  );
}

/** The page a Biorouter Browser address names, without its scheme. */
function browserPage(url: unknown): string | null {
  if (typeof url !== 'string' || !url.trim()) return null;
  const bare = url
    .trim()
    .replace(/^https?:\/\//i, '')
    .replace(/\/$/, '');
  return bare.length > 60 ? `${bare.slice(0, 59)}…` : bare;
}

/** BB-09: one row per Biorouter Browser call, in the words of what it did. */
function summarizeBiorouterBrowserCall(
  toolName: string,
  args: Record<string, unknown>
): string | null {
  const ref = typeof args.ref === 'string' ? args.ref : null;
  switch (toolName) {
    case 'browser_open': {
      const page = browserPage(args.url);
      return page ? `Opening ${page}` : 'Opening a page';
    }
    case 'browser_navigate': {
      const action = namedArgument(args, ['action']);
      if (action === 'reload') return 'Reloading the page';
      if (action === 'stop') return 'Stopping the page load';
      return action === 'forward' ? 'Going forward a page' : 'Going back a page';
    }
    case 'browser_snapshot':
      return 'Taking a snapshot of the page';
    case 'browser_read':
      return ref ? `Reading ${ref} on the page` : 'Reading the page';
    case 'browser_screenshot':
      return 'Capturing the page';
    case 'browser_scroll': {
      const direction = namedArgument(args, ['direction']);
      return direction ? `Scrolling the page ${direction}` : `Scrolling ${ref ?? 'the page'}`;
    }
    case 'browser_hover':
      return ref ? `Hovering ${ref}` : 'Hovering an element';
    case 'browser_drag': {
      const from = namedArgument(args, ['from']);
      const to = namedArgument(args, ['to']);
      return from && to ? `Dragging ${from} to ${to}` : 'Dragging on the page';
    }
    case 'browser_wait':
      return 'Waiting for the page';
    case 'browser_click':
      return ref ? `Clicking ${ref}` : 'Clicking on the page';
    case 'browser_fill':
      return ref ? `Filling ${ref}` : 'Filling a field';
    case 'browser_type':
      return ref ? `Typing into ${ref}` : 'Typing on the page';
    case 'browser_press': {
      const key = namedArgument(args, ['key']);
      return key ? `Pressing ${key}` : 'Pressing a key';
    }
    case 'browser_select':
      return ref ? `Choosing in ${ref}` : 'Choosing an option';
    case 'browser_dialog':
      return 'Answering a page dialog';
    default:
      return null;
  }
}

const summarizeBrowserTabs = (args: Record<string, unknown>): string => {
  const action = namedArgument(args, ['action']);
  if (action === 'list') return 'Listing browser tabs';
  if (action === 'new') return 'Opening a new browser tab';
  if (action === 'close') return 'Closing a browser tab';
  if (action === 'select') return 'Selecting a browser tab';
  return 'Managing browser tabs';
};

/** Arguments a collapsed row never shows: free text and anything secret-like. */
const HIDDEN_ARGUMENT = /(?:content|text|body|password|secret|token|credential|api[_-]?key)/i;
/** Machine IDs live in the well's Input section, not on the row (principle 10). */
const ID_ARGUMENT = /(?:^|[_-])(?:ids?|uuid)$|^ids?$/i;
const ID_ARGUMENT_CAMEL = /[a-z0-9](?:Ids?|Uuid|UUID)$/;
const MACHINE_VALUE =
  /^(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{24,})$/i;
const MAX_ARGUMENT_VALUE_LENGTH = 40;

/**
 * The one argument VALUE a collapsed row may carry after its action ("Managing
 * schedule · sessions"), or null. Never a key: "Action: sessions · Limit: 50"
 * was the identifier leaking onto the line. Only a string that says something
 * qualifies; a number, a flag, a wildcard or an ID means nothing without its
 * key, and the well's Input section shows every argument with its key.
 */
const collapsedArgumentValue = (args: Record<string, unknown>): string | null => {
  for (const [key, value] of Object.entries(args)) {
    if (typeof value !== 'string') continue;
    if (HIDDEN_ARGUMENT.test(key) || ID_ARGUMENT.test(key) || ID_ARGUMENT_CAMEL.test(key)) {
      continue;
    }
    const text = value.replace(/\s+/g, ' ').trim();
    if (!/[\p{L}\p{N}]/u.test(text) || MACHINE_VALUE.test(text)) continue;
    // Prose keeps its opening words; a path or a command keeps both ends.
    if (!/\s/.test(text)) return compactValue(basename(text), MAX_ARGUMENT_VALUE_LENGTH);
    const characters = Array.from(text);
    return characters.length <= MAX_ARGUMENT_VALUE_LENGTH
      ? text
      : `${characters
          .slice(0, MAX_ARGUMENT_VALUE_LENGTH - 1)
          .join('')
          .trimEnd()}…`;
  }
  return null;
};

const withArgumentValue = (label: string, args: Record<string, unknown>): string => {
  const value = collapsedArgumentValue(args);
  return value ? `${label} · ${value}` : label;
};

/** "Rendering volcano plot" for a figure kind slug or a legacy per-kind tool name. */
const figureName = (identifier: string): string => {
  const words = toolNameWords(identifier);
  const kind = (words[0] === 'render' || words[0] === 'show' ? words.slice(1) : words).join('_');
  return FIGURE_NAMES[kind] ?? toolNamePhrase(kind);
};

/** Preserve historical figure names when replaying earlier tool calls. */
const summarizeFigureCall = (toolName: string, args: Record<string, unknown>): string | null => {
  const kind = typeof args.kind === 'string' && args.kind.trim() ? args.kind.trim() : null;
  if (toolName === 'present_surface') return FIGURE_COPY.present;
  if (toolName === 'describe_catalog') return FIGURE_COPY.catalog;
  if (toolName === 'render_figure') {
    return kind ? FIGURE_COPY.render(figureName(kind)) : FIGURE_COPY.renderAny;
  }
  if (toolName === 'describe_figure') {
    return kind ? FIGURE_COPY.describe(figureName(kind)) : FIGURE_COPY.describeAll;
  }
  if (toolName === 'render_dashboard') {
    return withArgumentValue(FIGURE_COPY.render(FIGURE_NAMES.dashboard), args);
  }
  if (/^(?:render|show)_/.test(toolName)) return FIGURE_COPY.render(figureName(toolName));
  return null;
};

/**
 * The words on a tool's row while it runs ("Reading package.json"); the row's
 * state conjugates the verb (`toolRowLabel`). A server that prefixes its tools
 * with its own name keeps that name's spelling ("Listing MedCP clinical
 * tables", V2-R2-5).
 */
export function summarizeToolCall(
  toolCall: ToolCallSummaryInput,
  toolResult?: unknown,
  { modelSetupIsTheirs = false }: SummaryContext = {}
): string {
  return spellServerName(
    describeToolCall(toolCall, toolResult, modelSetupIsTheirs),
    toolServerName(toolCall.name)
  );
}

/** What a row's words depend on beyond the call itself. */
interface SummaryContext {
  /** A `models` extension of the person's own holds the key ({@link useModelSetupIsTheirs}). */
  modelSetupIsTheirs?: boolean;
}

function describeToolCall(
  toolCall: ToolCallSummaryInput,
  toolResult: unknown,
  modelSetupIsTheirs: boolean
): string {
  const args = toolCall.arguments ?? {};
  const toolName = getToolName(toolCall.name);
  const toolWords = toolCallNameWords(toolCall.name);
  const hasToolWord = (...words: string[]) => words.some((word) => toolWords.includes(word));
  /**
   * The tool's name without the verb a branch matched, as words that read in a
   * sentence: `msagent_list_tables` under "list" is "msagent tables", so the
   * row says "Listing msagent tables", never "Listing Msagent List Tables".
   */
  const nameWithout = (...verbs: string[]): string => {
    const index = toolWords.findIndex((word) => verbs.includes(word));
    return toolNamePhrase(toolWords.filter((_, position) => position !== index));
  };
  const action = (gerund: string, ...verbs: string[]): string => {
    const subject = nameWithout(...verbs);
    return subject ? `${gerund} ${subject}` : gerund;
  };
  const target = firstPresent(args, [
    'path',
    'file',
    'file_path',
    'filename',
    'name',
    'uri',
    'url',
    'ref_id',
  ]);
  const targetName = target ? basename(target) : null;
  const command = firstPresent(args, ['cmd', 'command', 'script']);
  const operation = firstPresent(args, ['operation', 'action', 'method']);

  // Before the generic name-matching chain: a delegation must be identifiable
  // by its task, not by the fact that it is a delegation.
  if (toolName === 'subagent') return summarizeDelegation(args);
  if (toolName === 'workspace_orchestrate') return summarizeOrchestration(args);
  if (toolName === 'workspace_read_panel' || toolName === 'workspace_show_in_panel') {
    return summarizePanelCall(toolName, args);
  }
  // One row per batch, counting what it asked of how many chunks (owner addendum A1).
  if (toolCall.name === DECIDE_TOOL_NAME) return summarizeDecideCall(args);
  if (isModelCheckCall(toolCall.name, args, modelSetupIsTheirs)) {
    return summarizeModelCheckCall(args, resultRecord(toolResult));
  }

  const todoSummary = toolCall.name.startsWith('todo__')
    ? summarizeTodoCall(toolName, args, toolResult)
    : null;
  if (todoSummary) return todoSummary;

  const extensionManagerSummary = toolCall.name.startsWith('extensionmanager__')
    ? summarizeExtensionManagerCall(toolName, args)
    : null;
  if (extensionManagerSummary) return extensionManagerSummary;

  const skillsSummary = toolCall.name.startsWith('skills__')
    ? summarizeSkillsCall(toolName, args)
    : null;
  if (skillsSummary) return skillsSummary;

  const baseId = toolCall.name.startsWith('knowledge__') ? namedArgument(args, ['kb_id']) : null;
  const base = baseId === 'soul' ? 'Soul' : baseId;
  if (toolCall.name.startsWith('knowledge__')) {
    if (toolName === 'kb_get_active') return 'Checking the primary knowledge base';
    if (toolName === 'kb_list_bases') return 'Listing knowledge bases';
    // V2-R4-3: a create and a delete used to fall through to the generic
    // "Removing" chain and read "Removed KB base", which names no base. Every
    // other knowledge row names its base by `kb_id`; a create carries the id it
    // is about to give the base, so the three rows about one base spell it alike.
    if (toolName === 'kb_create_base') {
      const created = namedArgument(args, ['id', 'name']);
      return created ? `Creating knowledge base ${created}` : 'Creating a knowledge base';
    }
    if (toolName === 'kb_delete_base') {
      return base ? `Deleting knowledge base ${base}` : 'Deleting a knowledge base';
    }
    if (toolName === 'kb_list_pages')
      return `Listing pages in ${base ?? 'the primary knowledge base'}`;
    if (toolName === 'kb_read_page') {
      return `Reading ${targetName ?? 'a knowledge page'}${base ? ` in ${base}` : ''}`;
    }
    if (toolName === 'kb_search') {
      const query = summarizeSearchQuery(args.query);
      return `Searching ${base ?? 'knowledge bases'}${query ? ` for ${query}` : ''}`;
    }
  }

  // BB-09: the Biorouter Browser's rows name the action and the page or element, so a reader can
  // tell at a glance that the agent was on a web page, and where.
  const browserSummary = toolCall.name.startsWith('browser__')
    ? summarizeBiorouterBrowserCall(toolName, args)
    : null;
  if (browserSummary) return browserSummary;
  if (toolName === 'browser_tabs') return summarizeBrowserTabs(args);

  const figureSummary = /^(?:a2ui|autovisualiser|autovisualizer)__/.test(toolCall.name)
    ? summarizeFigureCall(toolName, args)
    : null;
  if (figureSummary) return figureSummary;

  // Matched on the FULL prefixed name, so another extension's `request` keeps its own label.
  if (toolCall.name.startsWith('crew__')) return summarizeCrewCall(toolName, args, toolResult);

  // code_execution's module tools and the skills loader carry their targets
  // under argument names (`module_path`, `terms`, `name`) the generic chains
  // don't know, so their labels degraded to the opaque "Read Module" /
  // "Search Modules" verbs the transcript audit flagged (#27). Name the exact
  // target in the collapsed row. Matched on the FULL prefixed name (the
  // built-in extensions register as `code_execution` / `skills`), so an
  // unrelated extension's same-named tool keeps its own generic label.
  if (toolCall.name === 'code_execution__read_module') {
    const modulePath = compactValue(args.module_path ?? '');
    return modulePath ? `Reading module ${modulePath}` : 'Reading a module';
  }
  if (toolCall.name === 'code_execution__search_modules') {
    const terms = summarizeSearchQuery(args.terms);
    return terms ? `Searching modules for ${terms}` : 'Searching modules';
  }
  if (toolCall.name === 'skills__loadSkill') {
    const skillName = compactValue(args.name ?? '');
    return skillName ? `Loading skill ${skillName}` : 'Loading a skill';
  }

  if (toolName === 'text_editor' || hasToolWord('editor')) {
    if (args.command === 'view' && targetName) return `Reading ${targetName}`;
    if (args.command === 'write' && targetName) return `Writing ${targetName}`;
    if (args.command === 'str_replace' && targetName) return `Editing ${targetName}`;
    if (targetName) return `Updating ${targetName}`;
  }

  if (toolName === 'shell' || toolName === 'exec_command' || hasToolWord('command')) {
    return command ? `Running ${lineValue(command)}` : `Running a command`;
  }

  if (toolName === 'apply_patch') return `Applying a code patch`;
  if (toolName === 'view_image')
    return targetName ? `Inspecting ${targetName}` : `Inspecting an image`;
  if (hasToolWord('screenshot')) return `Capturing a screenshot`;
  if (toolName.includes('imagegen')) return `Generating an image`;

  if (hasToolWord('read')) {
    return targetName
      ? `Reading ${targetName}`
      : withArgumentValue(action('Reading', 'read'), args);
  }

  if (hasToolWord('open')) {
    return targetName
      ? `Opening ${targetName}`
      : withArgumentValue(action('Opening', 'open'), args);
  }

  // `web_scrape` fetches a page; "Web Scrape for people" named neither the
  // action nor the page.
  if (hasToolWord('fetch', 'scrape')) {
    return targetName
      ? `Fetching ${targetName}`
      : withArgumentValue(action('Fetching', 'fetch', 'scrape'), args);
  }

  if (hasToolWord('write', 'update', 'edit')) {
    return targetName
      ? `Updating ${targetName}`
      : withArgumentValue(action('Updating', 'write', 'update', 'edit'), args);
  }

  if (hasToolWord('create')) {
    return targetName
      ? `Creating ${targetName}`
      : withArgumentValue(action('Creating', 'create'), args);
  }

  if (hasToolWord('delete', 'remove')) {
    return targetName
      ? `Removing ${targetName}`
      : withArgumentValue(action('Removing', 'delete', 'remove'), args);
  }

  if (hasToolWord('list')) {
    return targetName
      ? `Listing ${targetName}`
      : withArgumentValue(action('Listing', 'list'), args);
  }

  if (hasToolWord('search', 'query')) {
    const query = summarizeSearchQuery(
      firstPresent(args, ['q', 'query', 'search_query', 'image_query', 'pattern', 'name'])
    );
    return query
      ? `Searching for ${query}`
      : withArgumentValue(action('Searching', 'search', 'query'), args);
  }

  if (hasToolWord('download')) {
    return targetName
      ? `Downloading ${targetName}`
      : withArgumentValue(action('Downloading', 'download'), args);
  }

  if (hasToolWord('send', 'post')) {
    if (targetName) return `Sending to ${targetName}`;
    return withArgumentValue(
      hasToolWord('post') ? action('Posting', 'post') : action('Sending', 'send'),
      args
    );
  }

  // The operation names the action ("add_sheet" → "Adding sheet in a
  // spreadsheet"); without one, the generic action below names the tool.
  if (operation && (toolName === 'sheets_tool' || hasToolWord('sheet', 'sheets', 'spreadsheet'))) {
    return `${toolActionPhrase(toolNameWords(compactValue(operation)))} in a spreadsheet`;
  }

  if (
    operation &&
    (toolName === 'docs_tool' || hasToolWord('doc', 'docs', 'document', 'documents'))
  ) {
    return `${toolActionPhrase(toolNameWords(compactValue(operation)))} in a document`;
  }

  if (toolName === 'execute_code') {
    const toolGraph = normalizeToolGraph(args.tool_graph);
    if (toolGraph.length > 0) return summarizeToolGraph(toolGraph);
    return `Executing code`;
  }

  // Every other tool: its own name as an action, so the verb can carry the
  // state ("Ingesting conversation", "Ingested conversation"; a name with no
  // verb "Running x", "Ran x"), then one value at most. Never Title Case and
  // never an argument key (V2-04).
  const generic = `${toolActionPhrase(toolWords)}${base ? ` in ${base}` : ''}`;
  if (targetName) return `${generic} · ${targetName}`;
  return withArgumentValue(generic, args);
}

export const logToString = (logMessage: NotificationEvent) => {
  const message = logMessage.message as { method: string; params: unknown };
  const params = message.params as Record<string, unknown>;

  // Special case for the developer system shell logs
  if (
    params &&
    params.data &&
    typeof params.data === 'object' &&
    'output' in params.data &&
    'stream' in params.data
  ) {
    return `[${params.data.stream}] ${params.data.output}`;
  }

  // Issue #72: the developer shell's foreground heartbeat. A command that prints
  // nothing while it works — a big `find`, a slow query — used to leave the card
  // saying "Working through the tool call" indefinitely, which is
  // indistinguishable from a hung agent. Render its ready-made sentence rather
  // than the raw JSON the fallback below would produce.
  if (
    params &&
    params.data &&
    typeof params.data === 'object' &&
    'message' in params.data &&
    typeof (params.data as { message: unknown }).message === 'string'
  ) {
    return (params.data as { message: string }).message;
  }

  return typeof params.data === 'string' ? params.data : JSON.stringify(params.data);
};

const notificationToProgress = (notification: NotificationEvent): Progress => {
  const message = notification.message as { method: string; params: unknown };
  return message.params as Progress;
};

// Helper function to extract toolcall name
const getToolName = (toolCallName: string): string => {
  const lastIndex = toolCallName.lastIndexOf('__');
  if (lastIndex === -1) return toolCallName;

  return toolCallName.substring(lastIndex + 2);
};

function ToolCallView({
  isCancelledMessage,
  sessionId,
  toolRequestId,
  toolCall,
  toolResponse,
  notifications,
  turnActive = false,
  providerExecution = null,
  liveChat = false,
  onOpenArtifact,
  workingDir,
}: ToolCallViewProps) {
  const isToolDetails = toolCall?.arguments && Object.entries(toolCall.arguments).length > 0;

  const toolError = getToolResultError(toolResponse?.toolResult);
  const operationError = operationFailureText(operationFromToolResult(toolResponse?.toolResult));

  // Issue #56, DR-26 / Task 57. A cross-institutional refusal Gate C would clear
  // on a grant — the ONE refusal in this feature whose way out is a thing the
  // user does rather than a model they switch to. `null` for every other
  // failure, including the two sites that compose the same refusal without
  // consulting a grant.
  //
  // ⚠ **The tool-output guardrail does not touch this text, and the marker
  // parse below never needed repairing.** Recorded because the commit that
  // added the frame-stripping claimed otherwise. `cross_affiliation_refusal`
  // returns an `ErrorData`, so the refusal arrives on `toolResult.status ===
  // 'error'`, and `guard_tool_result` frames only the `Ok` branch. It reaches
  // `displayError` unframed, exactly as before. What IS framed is an MCP
  // result carrying `isError: true`, a different path through the same
  // function — that one is unwrapped, and it is not where this marker lives.
  //
  // ⚠ **Gated on the session as well as on the text, so ONE expression decides
  // both the card and the disclosure below.** A grant is keyed on a chat, and
  // the saved-transcript surface (`sessions/SessionViewComponents.tsx`) passes
  // none — so an offer there is an offer of nothing. Reading the session here
  // rather than only inside the card is what stops the two from drifting into
  // "expanded for a control that does not render".
  const acceptOffer = sessionId ? crossAffiliationOffer(toolError) : null;

  // Owner decision 4: a private chat refused a subagent on a public model is
  // told, under the refusal and to the person alone, that the chat can be made
  // public from History. The tool result never carries this line, so the agent
  // never reads it (`subagent/spawnRefusalHint.ts`). Only in a live chat on the
  // desktop: a saved or shared transcript has no chat to change, and a browser
  // cannot make a chat public at all (`sessions/declassifyOnBrowser.ts`).
  const refusalHint =
    sessionId && !isBrowserSurface() ? spawnRefusalHint(toolCall.name, toolError) : null;
  // Open until the person says otherwise: `null` means "never toggled", which
  // follows the offer, so a refusal that lands AFTER the row mounted (the row
  // was running) still opens onto its accept control.
  const [openChoice, setOpenChoice] = React.useState<boolean | null>(null);

  // Executed sub-call telemetry (#28): what a coordinated execute_code step
  // actually ran, with exact inputs and per-call status. Shown alongside the
  // declared tool_graph plan — never force-matched to it, since loops and
  // conditionals mean plan and execution can legitimately differ.
  const resultMeta = (toolResponse?.toolResult as ToolResultWithMeta | undefined)?.value?._meta;
  const executedCalls = isCodeExecutionTool(toolCall.name)
    ? normalizeExecutedCalls(resultMeta?.['biorouter/tool-calls'])
    : [];
  const droppedCallCount = isCodeExecutionTool(toolCall.name)
    ? resultMeta?.['biorouter/tool-calls-dropped']
    : undefined;
  const droppedExecutedCalls =
    typeof droppedCallCount === 'number' &&
    Number.isSafeInteger(droppedCallCount) &&
    droppedCallCount >= 0
      ? droppedCallCount
      : 0;

  // Status is derived from FACTS — is there a result, and is the turn still
  // running — never from "am I the last message". The old derivation keyed off
  // `!isStreamingMessage`, which flips false for a still-executing tool call the
  // instant any later message arrives, painting a pending card green "Finished".
  //
  // The response-less-after-the-turn-ended case still must not spin forever
  // (some backends never emit a tool response: cancelled turns, BioRouterMode
  // ::Chat skips, crashed extensions), so it routes to a distinct `interrupted`
  // state rather than a fabricated success.
  const loadingStatus: ToolLoadingStatus = toolResponse
    ? toolError
      ? 'error'
      : 'success'
    : turnActive
      ? 'loading'
      : 'interrupted';

  const toolResults =
    loadingStatus === 'success' && toolResponse?.toolResult
      ? getToolResultContent(toolResponse.toolResult)
      : [];
  const dictionaryAddRows =
    toolCall.name === 'dictionary__add_terms'
      ? toolResults.flatMap((content) => {
          if (!('text' in content) || typeof content.text !== 'string') return [];
          try {
            const value = JSON.parse(content.text) as {
              dictionary_rows?: Array<{
                id?: string;
                rev?: number;
                written?: string;
                status?: string;
                source?: string;
                reviewed?: boolean;
              }>;
            };
            return Array.isArray(value.dictionary_rows)
              ? value.dictionary_rows.filter((row) => typeof row.id === 'string')
              : [];
          } catch {
            return [];
          }
        })
      : [];
  const [settledDictionaryRows, setSettledDictionaryRows] = React.useState<ReadonlySet<string>>(
    new Set()
  );
  const [busyDictionaryRow, setBusyDictionaryRow] = React.useState<string | null>(null);
  // A row still asks the person for something (Add, or Keep and Undo) while the agent wrote it,
  // it is suggested or not yet reviewed, and nothing settled it here. Review in Dictionary shows
  // only while one does: a call whose every row is the person's own or already settled has
  // nothing left to review there (owner decision, 2026-11-13).
  const dictionaryRowAwaitsAction = (row: (typeof dictionaryAddRows)[number]) =>
    typeof row.id === 'string' &&
    !settledDictionaryRows.has(row.id) &&
    row.source === 'agent' &&
    (row.status === 'suggested' || (row.status === 'active' && row.reviewed === false));
  const dictionaryReviewOffered = dictionaryAddRows.some(dictionaryRowAwaitsAction);
  const actOnDictionaryRow = (
    id: string,
    term: string,
    action: 'accept' | 'keep' | 'undo',
    rev?: number
  ) => {
    if (action === 'undo' && (!Number.isSafeInteger(rev) || (rev ?? 0) < 1)) return;
    setBusyDictionaryRow(id);
    const call =
      action === 'accept'
        ? acceptTerms([id])
        : action === 'keep'
          ? keepTerms([id])
          : undoAgentAdd(id, rev!);
    void call.then((outcome) => {
      setBusyDictionaryRow(null);
      if (outcome.ok) setSettledDictionaryRows((current) => new Set([...current, id]));
      else
        toastError({ title: term || TOOL_ROW_COPY.dictionaryFailed, msg: outcome.error.message });
    });
  };

  const logs = notifications
    ?.filter((notification) => {
      const message = notification.message as { method?: string };
      return message.method === 'notifications/message';
    })
    .map(logToString);

  const progress = notifications
    ?.filter((notification) => {
      const message = notification.message as { method?: string };
      return message.method === 'notifications/progress';
    })
    .map(notificationToProgress)
    .reduce((map, item) => {
      const key = item.progressToken;
      if (!map.has(key)) {
        map.set(key, []);
      }
      map.get(key)!.push(item);
      return map;
    }, new Map<string, Progress[]>());

  const progressEntries = [...(progress?.values() || [])].map(
    (entries) => entries.sort((a, b) => b.progress - a.progress)[0]
  );

  // Map ToolLoadingStatus to ToolCallStatus
  const getToolCallStatus = (loadingStatus: ToolLoadingStatus): ToolCallStatus => {
    switch (loadingStatus) {
      case 'success':
        return 'success';
      case 'error':
        return 'error';
      case 'loading':
        return 'loading';
      default:
        // The turn ended with no answer: the verb says "Stopped", so the
        // spoken status must not say "pending".
        return 'stopped';
    }
  };

  const toolCallStatus = getToolCallStatus(loadingStatus);
  const modelSetupIsTheirs = useModelSetupIsTheirs();
  const toolSummary = summarizeToolCall(toolCall, toolResponse?.toolResult, {
    modelSetupIsTheirs,
  });
  // Where a Crew change went, from the daemon's answer (WI-16): only in the person's own chat on
  // the desktop, where Crew is and the click is theirs. A saved or shared transcript has no chat.
  const crewLinks = (() => {
    if (toolCall.name !== 'crew__change' || loadingStatus !== 'success' || !sessionId) return null;
    if (isBrowserSurface()) return null;
    const answer = resultRecord(toolResponse?.toolResult);
    const action = toolCall.arguments?.action;
    const target = crewChangeTarget(action, answer);
    const taskChat = crewTaskChat(action, answer);
    return target || taskChat ? <CrewChangeLinks target={target} taskChat={taskChat} /> : null;
  })();
  // A settings change's Undo and Open in Settings, from the person-only item the daemon adds to
  // the result. Only in a live chat: History, a run's detail and a shared transcript are records,
  // and History carries the chat's real session id, so `sessionId` alone would draw them there.
  const settingsRow = settingsToolRowFrom(toolCall.name, toolResults);
  const settingsActions =
    settingsRow && liveChat && sessionId && loadingStatus === 'success' ? (
      <SettingsToolRowActions row={settingsRow} sessionId={sessionId} />
    ) : null;
  // The verb carries the state ("Running ls", "Ran ls", "Failed to run ls",
  // "Stopped running ls"), so the row needs no suffix. The one exception is a
  // real progress message from a tool that is still working: issue #72's shell
  // heartbeat is how a quiet, slow command tells a person it is not hung.
  const siteAccessRequired = wasBlockedBySiteAccess(toolCall.name, toolError);
  const rowState: ToolRowState =
    loadingStatus === 'loading'
      ? 'running'
      : loadingStatus === 'error'
        ? siteAccessRequired
          ? 'site'
          : 'failed'
        : loadingStatus === 'interrupted'
          ? 'stopped'
          : 'done';
  const latestProgress = progressEntries[0]?.message;
  const latestLog = logs && logs.length > 0 ? logs[logs.length - 1] : undefined;
  // A model check: one line per model in place of the progress bar and the result's
  // JSON. The person asked for it on a card, so what it found shows without a click;
  // a read of earlier checks stays closed.
  const isModelCheck = isModelCheckCall(toolCall.name, toolCall.arguments, modelSetupIsTheirs);
  const modelCheck = !isModelCheck
    ? null
    : loadingStatus === 'loading'
      ? parseModelCheckProgress(progressEntries[0]?._meta)
      : loadingStatus === 'success'
        ? parseModelCheckResult(resultRecord(toolResponse?.toolResult))
        : null;
  const isOpen =
    openChoice ??
    (acceptOffer !== null || (modelCheck !== null && toolCall.name === 'models__change'));
  // While a check runs, its line is the row's own label ("Checking 2 of 4: OpenAI, reply").
  const modelCheckLine = isModelCheck && loadingStatus === 'loading' ? latestProgress : undefined;
  const liveDetail =
    !modelCheckLine && loadingStatus === 'loading' && (latestProgress || latestLog)
      ? compactValue(latestProgress || latestLog, MAX_LIVE_DETAIL_LENGTH)
      : null;

  // One answer to "which glyph": the full name first, then the arguments
  // (`text_editor` view vs write), then the extension's family (WS-ICONS).
  const glyph = toolGlyphFor(toolCall.name, toolCall.arguments);
  const toolName = getToolName(toolCall.name);
  const toolGraph = normalizeToolGraph(toolCall.arguments?.tool_graph);
  const code = toolCall.arguments?.code as unknown as string | undefined;
  const hasToolGraph = toolName === 'execute_code' && toolGraph.length > 0;
  const listedResults = isCancelledMessage
    ? []
    : toolResults.filter(
        (result) =>
          !(
            toolError &&
            'text' in result &&
            typeof result.text === 'string' &&
            result.text.trim() === toolError.trim()
          )
      );
  // A command that printed nothing answers with blank text. Drawn as is, that
  // was an "Output" label over nothing (V2-19); it says "No output" instead.
  const visibleResults = listedResults.filter((result) => {
    if (isBlankTextResult(result)) return false;
    if (isEmbeddedResource(result) && isDrawnBelow(result.resource)) return false;
    if (isSettingsRowItem(toolCall.name, result)) return false;
    if (
      toolCall.name !== 'dictionary__add_terms' ||
      !('text' in result) ||
      typeof result.text !== 'string'
    )
      return true;
    try {
      return !Array.isArray(
        (JSON.parse(result.text) as { dictionary_rows?: unknown }).dictionary_rows
      );
    } catch {
      return true;
    }
  });
  // A figure or a view is drawn under the row, so a call that answered with one printed something.
  const outputWasBlank =
    visibleResults.length === 0 &&
    listedResults.some((result) => !isEmbeddedResource(result) || !isDrawnBelow(result.resource));
  const showProgress = toolResults.length === 0 && progressEntries.length > 0;
  const hasBody =
    hasToolGraph ||
    Boolean(isToolDetails) ||
    executedCalls.length > 0 ||
    droppedExecutedCalls > 0 ||
    Boolean(toolError) ||
    Boolean(operationError) ||
    (logs?.length ?? 0) > 0 ||
    showProgress ||
    visibleResults.length > 0 ||
    outputWasBlank;

  // The ONE deliberate visual difference in the whole mirror feature. A `child`
  // call ran in the coding agent's own sandbox and passed none of Biorouter's
  // gates, and a person reading a command row is entitled to know that. Quiet
  // by design: muted text in the row's own type, no badge, no colour (D-17).
  // `bridged` passed every gate an API provider's call passes, so it renders
  // with nothing here at all. The explanation sits in an InfoTip beside the
  // row, never in `title=`, so a keyboard reaches it.
  // A `decide` batch: one row whatever its size. Its well holds the questions and
  // the per-question counts, never the chunks (which may be hundreds of clinical
  // notes) and never the model's per-chunk table (owner addendum A1).
  const isDecideBatch = toolCall.name === DECIDE_TOOL_NAME;
  const decideMeta =
    isDecideBatch && loadingStatus === 'success' ? decideCallMeta(toolResponse?.toolResult) : null;
  const metaParts = [
    liveDetail,
    decideMeta,
    modelCheck && loadingStatus === 'success' ? modelCheckMeta(modelCheck) : null,
    todoSidecarMeta(toolCall.arguments, loadingStatus),
    providerExecution === 'child' ? TOOL_ROW_COPY.notGated : null,
  ]
    .filter((part): part is string => Boolean(part))
    .map((part) => `· ${part}`);

  const decideBody = isDecideBatch ? (
    <>
      <DecideToolSummary
        sessionId={sessionId}
        args={toolCall.arguments ?? {}}
        toolResult={loadingStatus === 'success' ? toolResponse?.toolResult : undefined}
        onOpenArtifact={onOpenArtifact}
      />
      {toolError && (
        <div className="flex min-w-0 flex-col gap-2">
          <ToolFailureNotice title={TOOL_ROW_COPY.error} message={toolError} />
        </div>
      )}
      {showProgress && (
        <TranscriptRowSection label={TOOL_ROW_COPY.progress}>
          {progressEntries.map((entry, index) => (
            <ToolProgress
              key={index}
              progress={entry.progress}
              total={entry.total}
              message={entry.message}
            />
          ))}
        </TranscriptRowSection>
      )}
    </>
  ) : null;

  const body = hasBody ? (
    <>
      {hasToolGraph ? (
        <>
          <ToolGraphView toolGraph={toolGraph} code={typeof code === 'string' ? code : undefined} />
          <ToolDetailsView
            toolCall={{
              arguments: Object.fromEntries(
                Object.entries(toolCall.arguments).filter(
                  ([key]) => key !== 'tool_graph' && key !== 'code'
                )
              ),
            }}
          />
        </>
      ) : isToolDetails ? (
        <ToolDetailsView toolCall={toolCall} />
      ) : null}

      {(executedCalls.length > 0 || droppedExecutedCalls > 0) && (
        <ExecutedCallsView calls={executedCalls} dropped={droppedExecutedCalls} />
      )}

      {operationError && !toolError && (
        <div className="flex min-w-0 flex-col gap-2">
          <ToolFailureNotice title="Operation failed" message={operationError} />
          <span className="text-supporting text-text-muted">
            Status lookup completed successfully.
          </span>
        </div>
      )}

      {toolError && (
        <div className="flex min-w-0 flex-col gap-2">
          {siteAccessRequired ? (
            <p className="text-supporting text-text-muted">{TOOL_ROW_COPY.siteAccessDetail}</p>
          ) : (
            <ToolFailureNotice title={TOOL_ROW_COPY.error} message={toolError} />
          )}
          {refusalHint && <p className="text-supporting text-text-muted">{refusalHint}</p>}
          {/*
            Issue #56, DR-26 / Task 57 — the accept control, on the surface the
            refusal lands on and directly under the daemon's own words. DR-26
            rules warn-then-allow-if-the-user-insists; without this the refusal
            arrived, the model was told to ask, and the person at the keyboard
            had nothing to press.
          */}
          {acceptOffer && (
            <CrossAffiliationAcceptCard sessionId={sessionId} extension={acceptOffer.extension} />
          )}
        </div>
      )}

      {logs && logs.length > 0 && (
        <ToolLogsView logs={logs} working={loadingStatus === 'loading'} />
      )}

      {showProgress && (
        <TranscriptRowSection label={TOOL_ROW_COPY.progress}>
          {progressEntries.map((entry, index) => (
            <ToolProgress
              key={index}
              progress={entry.progress}
              total={entry.total}
              message={entry.message}
            />
          ))}
        </TranscriptRowSection>
      )}

      {outputWasBlank && (
        <TranscriptRowSection label={TOOL_ROW_COPY.output}>
          <div className="text-supporting text-text-muted">{TOOL_ROW_COPY.noOutput}</div>
        </TranscriptRowSection>
      )}

      {visibleResults.map((result, index) => (
        <ToolResultView
          key={index}
          result={result}
          onOpenArtifact={onOpenArtifact}
          workingDir={workingDir}
        />
      ))}
    </>
  ) : null;

  return (
    // ⚠ A grantable cross-institutional refusal starts EXPANDED (issue #56, Task
    // 57). A failed tool call is otherwise a collapsed line, and a way out that
    // only exists behind a disclosure most people never open is the hard block
    // this task exists to remove, one click further away. Every other failure
    // keeps the quiet default — including this same refusal replayed in a saved
    // transcript, where `acceptOffer` is null because there is no chat to accept
    // against and the disclosure would open onto nothing.
    <TranscriptRow
      icon={glyph.Icon}
      glyph={glyph.kind}
      label={
        modelCheckLine ??
        (operationError && !toolError
          ? `Operation failed · ${toolRowLabel(toolSummary, rowState)}`
          : toolRowLabel(toolSummary, rowState))
      }
      meta={metaParts.length > 0 ? metaParts.join(' ') : undefined}
      running={loadingStatus === 'loading'}
      // A failed call says so before it is opened: the verb ("Failed to …")
      // and the line's ink, not only the well's "Tool call failed" (V2-11).
      tone={rowState === 'failed' || operationError ? 'danger' : 'muted'}
      statusLabel={
        operationError && !toolError
          ? 'Operation failed; status lookup completed'
          : siteAccessRequired
            ? TOOL_ROW_COPY.siteAccessStatus
            : TOOL_ROW_COPY.statusLabel(toolCallStatus)
      }
      open={isOpen}
      onOpenChange={setOpenChoice}
      triggerClassName="br-tool-disclosure"
      // The terms, each with its own Keep and Undo, and Review in Dictionary take their own line
      // under the label: beside it they squeezed the label to "Added te…" in the 760px column.
      // The line shows only while a row awaits the person; once none does, it goes whole.
      trailingPlacement={dictionaryReviewOffered ? 'below' : 'inline'}
      trailing={
        dictionaryReviewOffered ? (
          <span
            className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1"
            data-testid="dictionary-tool-actions"
          >
            {dictionaryAddRows.map((row) => {
              const id = row.id;
              if (!id || !dictionaryRowAwaitsAction(row)) return null;
              const suggested = row.status === 'suggested';
              // The term the call recorded, drawn beside its own buttons and named in each, so
              // a call that added two terms never reads "Keep Undo Keep Undo". The agent wrote
              // it, so it is drawn as untrusted text. A row from before the rows carried it
              // keeps the plain labels.
              const term =
                typeof row.written === 'string' ? sanitizeUntrustedLabel(row.written, 64) : '';
              const named = (name: (value: string) => string) => (term ? name(term) : undefined);
              return (
                <span
                  key={id}
                  className="flex min-w-0 max-w-full items-center gap-1"
                  data-dictionary-term={id}
                >
                  {term ? (
                    <span
                      className="min-w-0 truncate text-secondary text-text-default"
                      data-testid="dictionary-tool-term"
                    >
                      {term}
                    </span>
                  ) : null}
                  {suggested ? (
                    <Button
                      type="button"
                      size="xs"
                      variant="link"
                      aria-label={named(TOOL_ROW_COPY.dictionaryAddName)}
                      data-dictionary-call-id={toolRequestId}
                      data-dictionary-row-id={id}
                      data-dictionary-action="accept"
                      data-dictionary-rev={row.rev}
                      disabled={busyDictionaryRow === id}
                      onClick={() => actOnDictionaryRow(id, term, 'accept')}
                    >
                      {TOOL_ROW_COPY.dictionaryAdd}
                    </Button>
                  ) : (
                    <>
                      <Button
                        type="button"
                        size="xs"
                        variant="link"
                        aria-label={named(TOOL_ROW_COPY.dictionaryKeepName)}
                        disabled={busyDictionaryRow === id}
                        data-dictionary-call-id={toolRequestId}
                        data-dictionary-row-id={id}
                        data-dictionary-action="keep"
                        data-dictionary-rev={row.rev}
                        onClick={() => actOnDictionaryRow(id, term, 'keep')}
                      >
                        {TOOL_ROW_COPY.dictionaryKeep}
                      </Button>
                      {Number.isSafeInteger(row.rev) && (row.rev ?? 0) >= 1 ? (
                        <Button
                          type="button"
                          size="xs"
                          variant="link"
                          aria-label={named(TOOL_ROW_COPY.dictionaryUndoName)}
                          disabled={busyDictionaryRow === id}
                          data-dictionary-call-id={toolRequestId}
                          data-dictionary-row-id={id}
                          data-dictionary-action="undo"
                          data-dictionary-rev={row.rev}
                          onClick={() => actOnDictionaryRow(id, term, 'undo', row.rev)}
                        >
                          {TOOL_ROW_COPY.dictionaryUndo}
                        </Button>
                      ) : null}
                    </>
                  )}
                </span>
              );
            })}
            <Button type="button" size="xs" variant="link" onClick={openDictionaryPage}>
              {TOOL_ROW_COPY.dictionaryReview}
            </Button>
          </span>
        ) : providerExecution === 'child' || crewLinks || settingsActions ? (
          <>
            {providerExecution === 'child' && (
              <InfoTip label={TOOL_ROW_COPY.notGatedName} help={TOOL_ROW_COPY.notGatedHelp} />
            )}
            {crewLinks}
            {settingsActions}
          </>
        ) : undefined
      }
    >
      {decideBody ?? (modelCheck ? <ModelCheckToolSummary view={modelCheck} /> : body)}
    </TranscriptRow>
  );
}

/** Longest live progress line the collapsed row carries before it is elided. */
const MAX_LIVE_DETAIL_LENGTH = 64;

/**
 * The dispatch's own wrapper on a failed call, "`workspace__subagent` failed: ", which
 * names the tool by its id. The row's label already says what failed in words.
 */
const DISPATCH_FAILURE_WRAPPER = /^`[A-Za-z0-9_.-]+` failed: /;

/** A JSON-RPC error code ahead of its message ("-32602: "), as the MCP error prints it. */
const JSON_RPC_CODE = /^-32\d{3}: /;

/**
 * A failed call's text without the two machine prefixes the daemon put in front of
 * the sentence: "`workspace__subagent` failed: -32602: This chat is running on a public
 * model..." reads "This chat is running on a public model..." (live QA, 2026-11-12, a
 * refused subagent). The daemon now writes the plain sentence; a chat saved before keeps
 * the prefixes, so the card drops them. Anything else, and a text that is only a prefix,
 * is left as it came.
 */
export function plainToolFailureText(text: string): string {
  let rest = text.trimStart();
  const wrapper = DISPATCH_FAILURE_WRAPPER.exec(rest);
  if (wrapper) rest = rest.slice(wrapper[0].length);
  const code = JSON_RPC_CODE.exec(rest);
  if (code) rest = rest.slice(code[0].length);
  return rest.trim() ? rest : text;
}

/**
 * A failed call's error, in the words the person reads: without the error
 * taxonomy's `[tool_error …]` header and its advice to the agent, and a
 * repetition stop as one plain sentence (`utils/repetitionStop.ts`). Callers
 * that parse the raw text (the cross-affiliation offer) read it before this.
 */
function ToolFailureNotice({ title, message }: { title?: string; message: string }) {
  // The wrapper and the code come off first: the taxonomy's header can only be
  // recognised at the start of the text, and in a display it follows the code.
  const shown = personFacingToolError(plainToolFailureText(message));
  return (
    <div role="alert" className="min-w-0">
      {title && <div className="text-secondary text-text-danger">{title}</div>}
      <ToolContentPreview text={shown}>
        {(text) => (
          <pre className="mt-1 whitespace-pre-wrap break-words font-mono text-code text-text-default [overflow-wrap:anywhere]">
            {text}
          </pre>
        )}
      </ToolContentPreview>
    </div>
  );
}

function ToolDetailsView({ toolCall }: { toolCall: { arguments: Record<string, unknown> } }) {
  if (Object.keys(toolCall.arguments).length === 0) return null;
  return (
    <TranscriptRowSection label={TOOL_ROW_COPY.input}>
      <ToolCallArguments args={toolCall.arguments as Record<string, ToolCallArgumentValue>} />
    </TranscriptRowSection>
  );
}

interface ToolGraphViewProps {
  toolGraph: ToolGraphNode[];
  code?: string;
}

function ToolGraphView({ toolGraph, code }: ToolGraphViewProps) {
  // The one shared palette (styles/codeTheme.ts) — the same source chat code
  // blocks and the artifact panel read, so the generated-code view can never
  // drift from them. Both hooks are non-throwing outside a provider.
  const codeStyle = codeThemesByFamily[useThemeFamily()][useResolvedTheme()];

  return (
    <>
      <TranscriptRowSection label={TOOL_ROW_COPY.steps}>
        <ol className="overflow-x-auto whitespace-pre-wrap text-secondary text-text-muted">
          {toolGraph.map((node, index) => {
            const dependencies = node.depends_on.map((dependency) => dependency + 1).join(', ');
            return (
              <li key={index} title={TOOL_ROW_COPY.stepTool(node.tool)}>
                {index + 1}. {toolGraphNodeLabel(node)}
                {dependencies && TOOL_ROW_COPY.stepUses(dependencies)}
              </li>
            );
          })}
        </ol>
      </TranscriptRowSection>
      {code && (
        <TranscriptRowSection label={TOOL_ROW_COPY.code}>
          {/* Straight on the well's fill (one unit off `--background-well`,
              the ground the syntax palettes are measured on, in light; equal
              in dark): a second box inside the well would be a box in a box.
              No line numbers, so long lines may wrap (never combine wrapping
              with line numbers in react-syntax-highlighter). */}
          <div className="w-full overflow-x-auto">
            <ToolContentPreview text={code}>
              {(text) => (
                <SyntaxHighlighter
                  style={codeStyle}
                  language="javascript"
                  PreTag="div"
                  customStyle={{
                    margin: 0,
                    padding: 0,
                    background: 'transparent',
                    width: '100%',
                    maxWidth: '100%',
                  }}
                  codeTagProps={{
                    style: {
                      whiteSpace: 'pre-wrap',
                      wordBreak: 'break-word',
                      overflowWrap: 'break-word',
                      fontFamily: CODE_FONT_FAMILY,
                      fontSize: CODE_FONT_SIZE,
                      lineHeight: CODE_LINE_HEIGHT,
                    },
                  }}
                  showLineNumbers={false}
                  wrapLines={false}
                >
                  {text}
                </SyntaxHighlighter>
              )}
            </ToolContentPreview>
          </div>
        </TranscriptRowSection>
      )}
    </>
  );
}

/** Parse a recorded args JSON string; null if truncated/malformed. */
function parsedCallArguments(args?: string): Record<string, ToolCallArgumentValue> | null {
  if (!args) return null;
  try {
    const parsed: unknown = JSON.parse(args);
    const record = recordOf(parsed);
    return record ? (record as Record<string, ToolCallArgumentValue>) : null;
  } catch {
    return null;
  }
}

/**
 * The EXECUTED sub-calls of a coordinated step (#28): which tools actually
 * ran, with which exact inputs, and which one failed — so a failed step is
 * attributable to a specific call instead of reading as "the step failed".
 */
function ExecutedCallsView({ calls, dropped }: { calls: ExecutedToolCall[]; dropped: number }) {
  const total = calls.length + dropped;
  return (
    <TranscriptRowSection
      label={
        dropped > 0
          ? TOOL_ROW_COPY.recordedCalls(calls.length, total)
          : TOOL_ROW_COPY.executedCalls(calls.length)
      }
    >
      <div className="flex min-w-0 flex-col gap-2">
        {calls.map((call, index) => (
          <ExecutedCallRow key={index} call={call} />
        ))}
        {dropped > 0 && (
          <div className="flex items-center gap-1 text-supporting text-text-muted">
            <span>{TOOL_ROW_COPY.notRecorded(dropped)}</span>
            <InfoTip
              label={TOOL_ROW_COPY.notRecorded(dropped)}
              help={TOOL_ROW_COPY.notRecordedHelp(dropped)}
            />
          </div>
        )}
      </div>
    </TranscriptRowSection>
  );
}

function ExecutedCallRow({ call }: { call: ExecutedToolCall }) {
  const operationError = operationFailureText(call.operation ?? null);
  const siteAccessRequired =
    call.status === 'error' && wasBlockedBySiteAccess(call.tool, call.error);
  const rowState = siteAccessRequired ? 'site' : call.status === 'error' ? 'failed' : 'done';
  const parsedArgs = parsedCallArguments(call.args);
  const taskSummary = call.todoTasks
    ? summarizeTodoBatch(parsedArgs ?? {}, call.todoTasks)
    : call.todoTask
      ? summarizeTodoCall(
          'todo_update',
          parsedArgs ?? {},
          undefined,
          lineValue(call.todoTask.title)
        )
      : null;
  // A script never runs Model setup's tools: they run only from the agent loop. So a `models__`
  // call here is an extension of the person's own, and its row is drawn as any tool's.
  const summary =
    taskSummary ??
    summarizeToolCall({ name: call.tool, arguments: parsedArgs ?? {} }, undefined, {
      modelSetupIsTheirs: true,
    });
  const glyph = toolGlyphFor(call.tool, parsedArgs);
  return (
    <div className="min-w-0">
      <TranscriptRow
        icon={glyph.Icon}
        glyph={glyph.kind}
        label={
          operationError && call.status === 'ok'
            ? `Operation failed · ${toolRowLabel(summary, 'done')}`
            : toolRowLabel(summary, rowState)
        }
        tone={rowState === 'failed' || operationError ? 'danger' : 'muted'}
        statusLabel={
          operationError && call.status === 'ok'
            ? 'Operation failed; status lookup completed'
            : siteAccessRequired
              ? TOOL_ROW_COPY.siteAccessStatus
              : TOOL_ROW_COPY.statusLabel(call.status === 'error' ? 'error' : 'success')
        }
      />
      <div className="flex min-w-0 flex-col gap-2 pl-6">
        {parsedArgs && Object.keys(parsedArgs).length > 0 ? (
          <ToolCallArguments args={parsedArgs} />
        ) : call.args ? (
          // Truncated/malformed JSON still shows the exact recorded text.
          <ToolContentPreview text={call.args}>
            {(text) => (
              <pre className="whitespace-pre-wrap break-all font-mono text-code text-text-muted">
                {text}
              </pre>
            )}
          </ToolContentPreview>
        ) : (
          <div className="text-supporting text-text-muted">{TOOL_ROW_COPY.noArguments}</div>
        )}
        {siteAccessRequired ? (
          <p className="text-supporting text-text-muted">{TOOL_ROW_COPY.siteAccessDetail}</p>
        ) : (
          call.error && <ToolFailureNotice message={call.error} />
        )}
        {operationError && <ToolFailureNotice title="Operation failed" message={operationError} />}
      </div>
    </div>
  );
}

interface ToolResultViewProps {
  result: Content;
  onOpenArtifact: (artifact: ArtifactSource) => void;
  workingDir?: string;
}

function ToolResultView({ result, onOpenArtifact, workingDir }: ToolResultViewProps) {
  const hasText = (c: Content): c is Content & { text: string } =>
    'text' in c && typeof (c as Record<string, unknown>).text === 'string';

  const hasImage = (c: Content): c is Content & { data: string; mimeType: string } => {
    if (!('data' in c && 'mimeType' in c)) return false;
    const mimeType = (c as Record<string, unknown>).mimeType;
    return typeof mimeType === 'string' && mimeType.startsWith('image');
  };

  const hasResource = (c: Content): c is Content & { resource: unknown } => 'resource' in c;

  return (
    <TranscriptRowSection label={TOOL_ROW_COPY.output}>
      {hasText(result) && (
        <ToolContentPreview text={result.text}>
          {(text, truncated) =>
            truncated ? (
              <pre className="whitespace-pre-wrap break-words font-mono text-code [overflow-wrap:anywhere]">
                {text}
              </pre>
            ) : (
              // Not `whitespace-pre-wrap` on the root: chat markdown already
              // turns each newline into a <br>, so pre-wrap drew every break
              // twice and a blank line between blocks. The well keeps a
              // paragraph's spaces itself (transcript-row.css).
              <MarkdownContent
                content={text}
                className="max-w-full overflow-x-auto"
                onOpenArtifact={onOpenArtifact}
                workingDir={workingDir}
              />
            )
          }
        </ToolContentPreview>
      )}
      {hasImage(result) && (
        <img
          {...pictureMark()}
          src={`data:${result.mimeType};base64,${result.data}`}
          alt={TOOL_ROW_COPY.imageAlt}
          className="h-auto max-w-full rounded-element"
          onError={(e) => {
            console.error('Failed to load image');
            e.currentTarget.style.display = 'none';
          }}
        />
      )}
      {hasResource(result) && (
        // ⚠ NOT `font-sans`. This is `JSON.stringify(…, null, 2)` in a <pre>
        // — the same value class the other two raw dumps in this file render
        // in `font-mono text-code` (ExecutedCallArguments above, and the
        // malformed-args fallback beside it). All three are disclosures of
        // ONE tool call, so expanding "Output" and "Executed calls"
        // put pretty-printed JSON on screen in two typefaces at once.
        // A proportional face also defeats the point of the <pre>: the
        // two-space indent `stringify` emits only reads as structure when the
        // glyphs are fixed-width. D-31 in styles/main.css: mono earns code.
        <ToolContentPreview text={JSON.stringify(result, null, 2)}>
          {(text) => (
            <pre className="font-mono text-code whitespace-pre-wrap break-all overflow-x-auto max-w-full">
              {text}
            </pre>
          )}
        </ToolContentPreview>
      )}
    </TranscriptRowSection>
  );
}

/**
 * Logs get a TAIL preview and a ceiling, and both were lost in the tool-call
 * restyle rather than decided against.
 *
 * The previous implementation held a ref that set `scrollTop = scrollHeight` on
 * every append and capped the box at `max-h-[20rem]`. Piping logs through the
 * shared preview dropped both: the preview shows the FIRST six lines, so a tool
 * running for a minute displayed its first second forever, and "Show more" then
 * expanded to the whole log with no max-height — an unbounded block in the
 * middle of the transcript, exactly where a long build or test run puts
 * thousands of lines.
 */
function ToolLogsView({ logs, working }: { logs: string[]; working: boolean }) {
  const boxRef = React.useRef<HTMLDivElement>(null);
  // `logs.length` rather than `logs`: the array identity changes on every
  // render, the length changes only when a line actually arrives.
  React.useEffect(() => {
    if (boxRef.current) boxRef.current.scrollTop = boxRef.current.scrollHeight;
  }, [logs.length]);

  return (
    <TranscriptRowSection label={working ? TOOL_ROW_COPY.liveLogs : TOOL_ROW_COPY.logs}>
      <ToolContentPreview text={logs.join('\n')} tail>
        {(text) => (
          <div ref={boxRef} className="max-h-80 overflow-y-auto" data-testid="tool-logs-box">
            <pre className="whitespace-pre-wrap break-words font-mono text-code text-text-muted">
              {text}
            </pre>
          </div>
        )}
      </ToolContentPreview>
    </TranscriptRowSection>
  );
}

/** The shared `Progress` bar, thin, with the tool's own message above it. */
const ToolProgress = ({ progress, total, message }: Omit<Progress, 'progressToken'>) => {
  const isDeterminate = typeof total === 'number' && total > 0;
  return (
    <div className="flex w-full min-w-0 flex-col gap-1">
      {message && <div className="text-supporting text-text-muted">{message}</div>}
      <ProgressBarPrimitive
        size="thin"
        value={isDeterminate ? progress : 0}
        max={isDeterminate ? total : 100}
        indeterminate={!isDeterminate}
        label={message || TOOL_ROW_COPY.progressLabel}
      />
    </div>
  );
};
