import type {
  CallToolResponse,
  Content,
  EmbeddedResource,
  Message,
  RawResource,
  ResourceContents,
} from '../../api';
import { proseOnly } from '../../a2ui/answerText';
import { selectToolSurface } from '../../a2ui/toolResource';
import { defaultChatStreamRegistry, isRunningState } from '../../hooks/chatStreamStore';
import type { ChatState } from '../../types/chatState';
import { getTextContent } from '../../types/message';
import { normalizeExternalHttpUrl } from '../../utils/externalUrl';
import { unwrapGuardrailFrameInContent } from '../../utils/guardrailFrame';
import { imageExtensionAlternation } from '../../utils/imageFormats';
import { sanitizeArtifactTitle } from '../../utils/untrustedText';
import { referencedFilePaths } from './artifactFileProvenance';
import { artifactKey, hostTitle } from './artifactIdentity';
import type { ArtifactSource } from './artifactTypes';
import {
  artifactSourceFromResource,
  artifactSourceFromResourceLink,
  basenameFromPath,
  fileArtifactPathsFromSuccessfulToolCall,
} from './artifactUtils';

/**
 * Every artifact a chat holds, by key, with its versions folded (artifacts.md 4.3).
 * The transcript and the side panel read it through `ArtifactChatContext`; the
 * number in Chat summary is `artifactSources(index)`, after the check that a file
 * the assistant only named is there (`useSessionArtifacts` in BaseChat.tsx). For a
 * chat that is not on screen, `chatArtifactIndex(sessionId)`.
 *
 * Keys: `fig:<id>` (an id from a figure tool or code execution), `app:<id>`,
 * `file:<path>`, `url:<href>`, `call:<toolRequestId>` (`:<n>` for the second
 * and later resource of one result, `~<n>` for a request id seen again), and for
 * any other resource its content key (`artifactIdentity.ts`), because its source
 * cannot carry a key. The answers' own views join in step 3, which is the first
 * to open one in the panel.
 *
 * `mentionedOnly` marks what only the assistant's words name: a path, which
 * shows only once it is found on disk (`applyMentionedFileGate`), or a link.
 */

export type ArtifactEntryKind =
  | 'figure'
  | 'report'
  | 'custom'
  | 'view'
  | 'app'
  | 'page'
  | 'file'
  | 'resource';

export interface ArtifactEntry {
  key: string;
  kind: ArtifactEntryKind;
  title: string;
  id?: string;
  /** The turn of the current version: visible person messages before it. */
  turn: number;
  messageIndex: number;
  callId?: string;
  /** 1 for the first version, one more for each later successful result. */
  version: number;
  mentionedOnly?: boolean;
  /** Title, caption and summary: the text alternative. */
  text(): string;
  source(): ArtifactSource | null;
}

export interface ArtifactIndex {
  /** Current versions, newest first. */
  entries: readonly ArtifactEntry[];
  /** The same entries in the order they first appeared: the panel's tab order. */
  ordered: readonly ArtifactEntry[];
  current(key: string): ArtifactEntry | undefined;
  byId(id: string): ArtifactEntry | undefined;
  /** Whether the result of `callId` is what `key` shows now. */
  isCurrent(key: string, callId: string): boolean;
  /** The turn the chat is in: the number of visible person messages. */
  lastTurn: number;
}

export const EMPTY_ARTIFACT_INDEX: ArtifactIndex = {
  entries: [],
  ordered: [],
  current: () => undefined,
  byId: () => undefined,
  isCurrent: () => true,
  lastTurn: 0,
};

/**
 * What the chat made or named, in the order it first appeared. A link the assistant
 * only wrote is in the index, for the start page, and not here.
 */
export function artifactSources(index: ArtifactIndex): ArtifactSource[] {
  return index.ordered.flatMap((entry) => {
    if (entry.kind === 'page' && entry.mentionedOnly) return [];
    const source = entry.source();
    return source ? [source] : [];
  });
}

const FIGURE_ID = /^[a-z0-9][a-z0-9-]{0,39}$/;
const FIGURE_TOOLS = /^(?:a2ui|autovisualiser|autovisualizer)__render_(?:figure|dashboard)$/;
const CODE_EXECUTION = 'code_execution__execute_code';
const ARTIFACT_META = 'biorouter/artifact';
const DASHBOARD_URI_PREFIX = 'ui://dashboard/';
const APP_URI = /^ui:\/\/agent[-_]drafter\/([^/?#]+)$/i;
// Only Application Drafter's own results are an app, whatever address another tool gives its page:
// an app may open the side panel, and its newest result replaces the one before.
const APP_TOOLS = /^agent_drafter__/;

// The prose half: what may follow a path in a sentence,
// files by a closed list of extensions, and a folder only by its trailing slash.
const ARTIFACT_PATH_ANCHOR = String.raw`(?:file://|~[\\/]|\.{1,2}[\\/]|[a-z]:[\\/]|/|\\\\)`;
const ARTIFACT_PATH_TAIL = String.raw`(?=$|[\s)\]},;]|[.!?](?=$|[\s)\]},;]))`;
const ARTIFACT_PATH_BODY = String.raw`[^\s)\]}\x60"'<>]`;
let previewablePath: RegExp | null = null;
function previewablePathPattern() {
  previewablePath ??= new RegExp(
    String.raw`(?<![^\s(\[{])${ARTIFACT_PATH_ANCHOR}(?:` +
      String.raw`${ARTIFACT_PATH_BODY}+\.(?:` +
      `html?|${imageExtensionAlternation()}|` +
      String.raw`pdf|docx|xlsx|pptx|ipynb|sql|md|qmd|rmd|txt|log|json|csv|tsv|ya?ml|toml|xml|css|ts|tsx|js|jsx|py|r|rs|go|java|c|cpp|h|hpp)(?::\d+|#L\d+|%[^\s)\]}\x60"'<>.,!?;]*)?` +
      String.raw`|${ARTIFACT_PATH_BODY}*[\\/]` +
      String.raw`)${ARTIFACT_PATH_TAIL}`,
    'gi'
  );
  return previewablePath;
}

type Call = { name: string; arguments: unknown; metadata?: Record<string, unknown> };

interface Slot {
  key: string;
  kind: ArtifactEntryKind;
  title: string;
  id?: string;
  turn: number;
  messageIndex: number;
  callId?: string;
  version: number;
  mentionedOnly?: boolean;
  path?: string;
  source: ArtifactSource | null;
  /** What the old collector deduplicated by: byte-identical results are one. */
  contentKey?: string;
  /** What `text()` adds to the title; read only when asked. */
  words(): string[];
}

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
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

function toolResultContent(toolResult: unknown): Content[] {
  const wrapped = toolResult as { status?: string; value?: CallToolResponse };
  const response =
    wrapped?.status === 'success' ? wrapped.value : (toolResult as CallToolResponse | undefined);
  if (!response || !Array.isArray(response.content)) return [];
  return response.content
    .filter((item) => {
      const annotations = (item as { annotations?: { audience?: string[] } }).annotations;
      return (
        annotations?.audience == null ||
        (Array.isArray(annotations.audience) && annotations.audience.includes('user'))
      );
    })
    .map(unwrapGuardrailFrameInContent);
}

function failed(toolResult: unknown): boolean {
  const result = record(toolResult);
  if (result?.status !== 'success') return true;
  const value = record(result.value);
  return !value || value.isError === true || value.is_error === true;
}

function toolCallOf(content: { toolCall: Record<string, unknown> }): Call | null {
  const call = content.toolCall as {
    status?: string;
    value?: { name?: string; arguments?: unknown };
  };
  if (call.status !== 'success' || typeof call.value?.name !== 'string') return null;
  return { name: call.value.name, arguments: call.value.arguments };
}

interface ArtifactMeta {
  id?: string;
  kind?: string;
  title?: string;
}

function artifactMeta(content: Content): ArtifactMeta | null {
  if (!isEmbeddedResource(content)) return null;
  const resource = content.resource as ResourceContents & { _meta?: unknown };
  const meta = record(record(resource._meta)?.[ARTIFACT_META]);
  if (!meta) return null;
  const text = (value: unknown, limit: number) =>
    typeof value === 'string' && value.trim() ? value.trim().slice(0, limit) : undefined;
  return {
    id: typeof meta.id === 'string' && FIGURE_ID.test(meta.id) ? meta.id : undefined,
    kind: text(meta.kind, 40),
    title: text(meta.title, 160),
  };
}

/** The summary in the Figure surface a built-in figure tool puts beside its page. */
function figureSummary(tool: string, contents: Content[]): string[] {
  const surface = selectToolSurface(tool, contents.filter(isEmbeddedResource));
  if (!surface) return [];
  try {
    const messages: unknown = JSON.parse(surface.source);
    const created = Array.isArray(messages) ? record(record(messages[0])?.createSurface) : null;
    const components = created?.components;
    const root = Array.isArray(components)
      ? components.map(record).find((component) => component?.component === 'Figure')
      : null;
    return typeof root?.summary === 'string' && root.summary.trim() ? [root.summary.trim()] : [];
  } catch {
    return [];
  }
}

function appIdOf(tool: string, source: ArtifactSource, uri: string): string | undefined {
  if (source.kind !== 'html' || !(APP_TOOLS.test(tool) || tool === CODE_EXECUTION))
    return undefined;
  return APP_URI.exec(uri)?.[1];
}

function entryKind(source: ArtifactSource, uri: string, meta: ArtifactMeta | null) {
  if (source.kind === 'externalUrl') return 'page';
  if (source.kind === 'file') return 'file';
  if (source.kind === 'view') return 'view';
  if (source.kind !== 'html') return 'resource';
  const address = uri.toLowerCase();
  if (
    address.startsWith(DASHBOARD_URI_PREFIX) ||
    meta?.kind === 'dashboard' ||
    meta?.kind === 'report'
  ) {
    return 'report';
  }
  if (meta?.kind === 'custom') return 'custom';
  return 'figure';
}

/**
 * Basenames that collide are widened to the shortest trailing path that tells
 * them apart (`a/data` and `b/data`); the full path stays the key.
 */
function disambiguateFileTitles(slots: Slot[]) {
  const counts = new Map<string, number>();
  for (const slot of slots) {
    if (slot.kind === 'file') counts.set(slot.title, (counts.get(slot.title) ?? 0) + 1);
  }
  const segmentsOf = (path: string) =>
    path
      .replace(/[/\\]+$/, '')
      .split(/[/\\]/)
      .filter(Boolean);
  const groups = new Map<string, Slot[]>();
  for (const slot of slots) {
    if (slot.kind === 'file' && slot.path && (counts.get(slot.title) ?? 0) > 1) {
      groups.set(slot.title, [...(groups.get(slot.title) ?? []), slot]);
    }
  }
  for (const group of groups.values()) {
    const segments = group.map((slot) => segmentsOf(slot.path as string));
    const deepest = Math.max(...segments.map((parts) => parts.length));
    let depth = 2;
    while (depth < deepest) {
      const labels = segments.map((parts) => parts.slice(-depth).join('/'));
      if (new Set(labels).size === labels.length) break;
      depth += 1;
    }
    group.forEach((slot, index) => {
      const label = segments[index].slice(-depth).join('/');
      if (label) slot.title = label;
    });
  }
}

// One result's sources, decoded once per response object: a chat that grows
// by a message does not decode its earlier figures again.
const decoded = new WeakMap<object, { content: Content; source: ArtifactSource | null }[]>();

function sourcesOf(response: object, toolResult: unknown) {
  let sources = decoded.get(response);
  if (!sources) {
    sources = toolResultContent(toolResult).map((content) => ({
      content,
      source: isEmbeddedResource(content)
        ? artifactSourceFromResource({ ...content, type: 'resource' as const }, 'Artifact')
        : isResourceLink(content)
          ? artifactSourceFromResourceLink(content)
          : null,
    }));
    decoded.set(response, sources);
  }
  return sources;
}

interface Mentions {
  paths: string[];
  links: { url: string; title: string }[];
}

const mentions = new WeakMap<Message, { workingDir?: string; found: Mentions }>();

function mentionsOf(message: Message, workingDir?: string): Mentions {
  const hit = mentions.get(message);
  if (hit && hit.workingDir === workingDir) return hit.found;
  const text = proseOnly(getTextContent(message));
  const found = {
    paths: referencedFilePaths(text, workingDir, previewablePathPattern()),
    links: webLinks(text),
  };
  mentions.set(message, { workingDir, found });
  return found;
}

/** The http(s) links of an answer, never those inside code or hidden context. */
function webLinks(text: string): Mentions['links'] {
  if (!/https?:\/\//i.test(text)) return [];
  const links = new Map<string, string>();
  const add = (target: string, title?: string) => {
    let url: string;
    try {
      url = normalizeExternalHttpUrl(target);
    } catch {
      return;
    }
    if (!links.has(url)) links.set(url, title ? sanitizeArtifactTitle(title) : hostTitle(url));
  };
  let prose = text
    .replace(/<info-msg>[\s\S]*?<\/info-msg>/gi, '')
    .replace(/<think>[\s\S]*?<\/think>/gi, '')
    .replace(/```[^\n]*\n[\s\S]*?```|~~~[^\n]*\n[\s\S]*?~~~/g, '')
    .replace(/`[^`\n]+`/g, '');
  prose = prose.replace(
    /!?\[([^\]\n]*)\]\((<https?:[^>\n]+>|https?:[^\s)]+)(?:\s+"[^"\n]*")?\)/gi,
    (match, title: string, target: string) => {
      // A picture's address is drawn in the answer; it is not a page to open.
      if (!match.startsWith('!')) add(target.replace(/^<|>$/g, ''), title.trim());
      return '';
    }
  );
  for (const [found] of prose.matchAll(/https?:\/\/[^\s<>"'\x60\])}]+/gi)) {
    add(found.replace(/[.,;:!?]+$/, ''));
  }
  return [...links].map(([url, title]) => ({ url, title }));
}

function contentKeyOf(source: ArtifactSource): string {
  return artifactKey(source.kind === 'html' ? { ...source, key: undefined } : source);
}

function entryOf(slot: Slot): ArtifactEntry {
  const source = slot.source;
  return {
    key: slot.key,
    kind: slot.kind,
    title: slot.title,
    ...(slot.id ? { id: slot.id } : {}),
    turn: slot.turn,
    messageIndex: slot.messageIndex,
    ...(slot.callId ? { callId: slot.callId } : {}),
    version: slot.version,
    ...(slot.mentionedOnly ? { mentionedOnly: true } : {}),
    text: () => [slot.title, ...slot.words()].join('\n'),
    source: () => {
      if (slot.kind === 'file' && slot.path) {
        return {
          kind: 'file',
          title: slot.title,
          path: slot.path,
          ...(slot.mentionedOnly ? { mentionedOnly: true as const } : {}),
        };
      }
      return source;
    },
  };
}

export function buildArtifactIndex(
  messages: Message[],
  workingDir?: string,
  streamingTextMessageIndex?: number
): ArtifactIndex {
  const order: Slot[] = [];
  const byKey = new Map<string, Slot>();
  const seenContent = new Set<string>();
  const calls = new Map<string, Call>();
  const responses = new Map<string, number>();
  const reportSlots = new Map<string, Slot>();
  // A key another version took over: a tab or a row that still holds it finds
  // the current version, and its own result reads as an earlier one.
  const replacedBy = new Map<string, string>();

  const turns: number[] = [];
  let turn = 0;
  for (const message of messages) {
    if (message.role === 'user' && message.metadata?.userVisible !== false) turn += 1;
    turns.push(turn);
  }

  const place = (slot: Slot) => {
    order.push(slot);
    byKey.set(slot.key, slot);
  };

  const addFile = (path: string, mentioned: boolean, messageIndex: number) => {
    const key = `file:${path}`;
    const known = byKey.get(key);
    if (known) {
      if (mentioned) return;
      // A tool call wrote what the prose only named: the receipt beats the claim.
      // It keeps its place in the tabs and takes the time it was last written.
      known.mentionedOnly = undefined;
      known.turn = turns[messageIndex] ?? 0;
      known.messageIndex = messageIndex;
      return;
    }
    seenContent.add(key);
    const title = basenameFromPath(path);
    place({
      key,
      kind: 'file',
      title,
      turn: turns[messageIndex] ?? 0,
      messageIndex,
      version: 1,
      ...(mentioned ? { mentionedOnly: true } : {}),
      path,
      source: { kind: 'file', title, path, ...(mentioned ? { mentionedOnly: true as const } : {}) },
      words: () => [path],
    });
  };

  const addLink = ({ url, title }: { url: string; title: string }, messageIndex: number) => {
    const key = `url:${url}`;
    if (byKey.has(key)) return;
    place({
      key,
      kind: 'page',
      title,
      turn: turns[messageIndex] ?? 0,
      messageIndex,
      version: 1,
      mentionedOnly: true,
      source: { kind: 'externalUrl', title, url },
      words: () => [url],
    });
  };

  // First the prose of every visible assistant message and the calls it made,
  // then the results, as the collector it replaces did.
  for (const [messageIndex, message] of messages.entries()) {
    if (message.role !== 'assistant' || message.metadata?.userVisible === false) continue;
    if (messageIndex !== streamingTextMessageIndex) {
      const found = mentionsOf(message, workingDir);
      for (const path of found.paths) addFile(path, true, messageIndex);
      for (const link of found.links) addLink(link, messageIndex);
    }
    for (const content of message.content) {
      if (content.type !== 'toolRequest') continue;
      const call = toolCallOf(content);
      if (call) calls.set(content.id, { ...call, metadata: content.metadata });
    }
  }

  for (const [messageIndex, message] of messages.entries()) {
    const messageTurn = turns[messageIndex] ?? 0;
    for (const content of message.content) {
      if (content.type !== 'toolResponse') continue;
      const call = calls.get(content.id);
      if (!call) continue;
      const seen = (responses.get(content.id) ?? 0) + 1;
      responses.set(content.id, seen);

      for (const path of fileArtifactPathsFromSuccessfulToolCall(
        call.name,
        call.arguments,
        workingDir,
        content.toolResult,
        call.metadata,
        content.metadata
      )) {
        addFile(path, false, messageIndex);
      }

      const takesIds = FIGURE_TOOLS.test(call.name) || call.name === CODE_EXECUTION;
      const callFailed = failed(content.toolResult);
      const results = sourcesOf(content, content.toolResult);
      let nth = 0;
      for (const { content: result, source } of results) {
        if (!source) continue;
        nth += 1;
        const meta = artifactMeta(result);
        const id = takesIds ? meta?.id : undefined;
        const uri = isEmbeddedResource(result)
          ? ((result.resource as { uri?: string } | undefined)?.uri ?? '')
          : '';
        const app = appIdOf(call.name, source, uri);
        const kind = app ? 'app' : entryKind(source, uri, meta);
        const callKey = `call:${content.id}${nth > 1 ? `:${nth}` : ''}${seen > 1 ? `~${seen}` : ''}`;
        const key = id
          ? `fig:${id}`
          : app
            ? `app:${app}`
            : source.kind === 'html'
              ? callKey
              : artifactKey(source);
        const title = source.kind === 'html' && meta?.title ? meta.title : source.title;
        const made: ArtifactSource =
          source.kind === 'html'
            ? {
                ...source,
                key,
                title,
                ...(id ? { id } : {}),
                ...(meta?.kind ? { figure: meta.kind } : {}),
                callId: content.id,
                titleKnown: Boolean(meta?.title),
              }
            : source;
        const slot: Slot = {
          key,
          kind,
          title,
          ...(id ? { id } : {}),
          turn: messageTurn,
          messageIndex,
          callId: content.id,
          version: 1,
          source: made,
          words: () =>
            source.kind === 'externalUrl'
              ? [source.url]
              : FIGURE_TOOLS.test(call.name)
                ? figureSummary(
                    call.name,
                    results.map((each) => each.content)
                  )
                : [],
        };

        if (source.kind === 'file') {
          // A `file:` resource is a link to a file, not a receipt that it was written.
          if (byKey.has(key)) continue;
          seenContent.add(key);
          place({ ...slot, callId: undefined, path: source.path, words: () => [source.path] });
          continue;
        }

        // One report per address and turn: a second render replaces the first
        // where it stands.
        const reportKey = uri.startsWith(DASHBOARD_URI_PREFIX) ? `${messageTurn}:${uri}` : null;
        const sameReport = reportKey ? reportSlots.get(reportKey) : undefined;
        const sameKey = byKey.get(key);
        const earlier = sameReport ?? (id || app ? sameKey : undefined);
        // A failed call never replaces a version, and with an id is not one.
        if (callFailed && (id || earlier)) continue;
        if (earlier) {
          if (earlier.key !== key) {
            byKey.delete(earlier.key);
            replacedBy.set(earlier.key, key);
            // The id this render carries may already name an entry elsewhere.
            const other = byKey.get(key);
            if (other) {
              order.splice(order.indexOf(other), 1);
              earlier.version = Math.max(earlier.version, other.version);
              for (const [address, slotOfReport] of reportSlots) {
                if (slotOfReport === other) reportSlots.set(address, earlier);
              }
            }
            replacedBy.delete(key);
            byKey.set(key, earlier);
          }
          if (earlier.contentKey) seenContent.delete(earlier.contentKey);
          const contentKey = contentKeyOf(source);
          seenContent.add(contentKey);
          Object.assign(earlier, { ...slot, contentKey, version: earlier.version + 1 });
          if (reportKey) reportSlots.set(reportKey, earlier);
          continue;
        }

        // A page the assistant linked and a tool then returned: the result wins.
        if (sameKey?.kind === 'page' && sameKey.mentionedOnly) {
          order.splice(order.indexOf(sameKey), 1);
        }
        const contentKey = contentKeyOf(source);
        if (!id && !app && seenContent.has(contentKey)) continue;
        seenContent.add(contentKey);
        slot.contentKey = contentKey;
        place(slot);
        if (reportKey) reportSlots.set(reportKey, slot);
      }
    }
  }

  disambiguateFileTitles(order);
  const ordered = order.map(entryOf);
  const position = new Map(ordered.map((entry, index) => [entry.key, index]));
  const entries = [...ordered].sort(
    (a, b) =>
      b.messageIndex - a.messageIndex || (position.get(b.key) ?? 0) - (position.get(a.key) ?? 0)
  );
  const live = new Map(ordered.map((entry) => [entry.key, entry]));
  const current = (key: string) => {
    let at = key;
    while (!live.has(at)) {
      const next = replacedBy.get(at);
      if (next === undefined) return undefined;
      at = next;
    }
    return live.get(at);
  };
  return {
    entries,
    ordered,
    current,
    byId: (id) => current(`fig:${id}`),
    isCurrent: (key, callId) => {
      const entry = current(key);
      // Files, pages and other resources have no versions to fall behind.
      return (
        !entry ||
        entry.kind === 'file' ||
        entry.kind === 'page' ||
        entry.kind === 'resource' ||
        entry.callId === callId
      );
    },
    lastTurn: turn,
  };
}

/**
 * What a transcript asks to open, as the chat knows it. A card reads its source from one result and
 * has no key for it; the index does, and an application it made several times is one application.
 */
export function indexedSource(index: ArtifactIndex, source: ArtifactSource): ArtifactSource {
  if (source.kind !== 'html' || source.key) return source;
  const same = index.entries.find((entry) => {
    const known = entry.source();
    return (
      known?.kind === 'html' && known.sourceUri === source.sourceUri && known.html === source.html
    );
  });
  const app = source.sourceUri?.match(APP_URI)?.[1];
  return (same ?? (app ? index.current(`app:${app}`) : undefined))?.source() ?? source;
}

/**
 * The answer that is still being written, which is read for the files it names only
 * once it is done: until then a path in it can be half a path.
 */
export function streamingAnswerIndex(
  chatState: ChatState,
  messages: readonly Message[]
): number | undefined {
  const last = messages.length - 1;
  return isRunningState(chatState) && messages[last]?.role === 'assistant' ? last : undefined;
}

/** The index of each transcript last asked for; a new message makes a new transcript. */
const indexed = new WeakMap<
  Message[],
  { workingDir?: string; streaming?: number; index: ArtifactIndex }
>();

/**
 * A chat's index from the messages this window holds, whether or not the chat is on
 * screen. A chat this window has not loaded has none, and asking never loads one.
 */
export function chatArtifactIndex(sessionId: string): ArtifactIndex {
  const snapshot = defaultChatStreamRegistry.peekController(sessionId)?.getSnapshot();
  if (!snapshot || snapshot.messages.length === 0) return EMPTY_ARTIFACT_INDEX;
  const { messages, session, chatState } = snapshot;
  const workingDir = session?.id === sessionId ? session.working_dir : undefined;
  const streaming = streamingAnswerIndex(chatState, messages);
  const known = indexed.get(messages);
  if (known && known.workingDir === workingDir && known.streaming === streaming) return known.index;
  const index = buildArtifactIndex(messages, workingDir, streaming);
  indexed.set(messages, { workingDir, streaming, index });
  return index;
}
