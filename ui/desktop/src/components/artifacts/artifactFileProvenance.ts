import { proseOnly } from '../../a2ui/answerText';
import type { Message } from '../../api';
import { getTextContent } from '../../types/message';
import { fileArtifactPathsFromSuccessfulToolCall, looksLikePreviewableFile } from './artifactUtils';
import { localFileBasename, resolveFileLink } from './artifactFileLinks';

type KnownPath = { path: string; afterMessage: number };
type PathIndex = { paths: KnownPath[]; byBasename: Map<string, KnownPath[]> };
type ProvenanceIndex = PathIndex & { sessionId: string; workingDir?: string };
const provenanceCache = new WeakMap<readonly Message[], ProvenanceIndex>();

// Belt and braces for the shape `sharedSessions.normalizeSharedMessages` fills
// in at the boundary. This index is built for EVERY message of both transcript
// renderers, so it is the first thing a malformed shared transcript reaches —
// and it is where the error boundary was measured. `?.` here contradicts the
// generated `Message` type on purpose: the type is a promise about the local
// daemon's payload, not about a remote one.
//
// A private chat's agent writes to a public one without its id (issue #56), so
// an `agent_injection` that names no chat is another chat's message, not this one's.
export function localOrigin(message: Message, sessionId: string): boolean {
  const provenance = message.metadata?.provenance;
  if (provenance?.fromSessionId) return provenance.fromSessionId === sessionId;
  return provenance?.kind !== 'agent_injection';
}

/** Only visible references, never examples inside fenced code or hidden context. */
export function referencedFilePaths(
  text: string,
  workingDir?: string,
  plainPathPattern?: RegExp
): string[] {
  const paths = new Set<string>();
  const add = (value: string) => {
    if (!/[\\/]/.test(value) || !looksLikePreviewableFile(value)) return;
    const resolved = resolveFileLink(value, workingDir);
    // A trailing separator is how a DIRECTORY announces itself in prose, and it
    // must not survive into the path. `/work/out/` and `/work/out` name the same
    // node, and the artifact list keys on the string — so leaving the slash on
    // opens the same folder twice under two tabs the moment the assistant writes
    // it both ways. (Only the absolute branch keeps it; the relative branch is
    // normalised by the resolver, which is exactly the kind of asymmetry that
    // makes the duplicate look like a different bug.)
    //
    // Safe to strip unconditionally: `looksLikePreviewableFile` has already
    // rejected a bare root (`/`, `~`, `C:`), so this can never empty the path.
    if (resolved.kind === 'resolved') paths.add(resolved.path.replace(/(?<=.)[\\/]+$/, ''));
  };
  let prose = text
    .replace(/<info-msg>[\s\S]*?<\/info-msg>/gi, '')
    .replace(/<think>[\s\S]*?<\/think>/gi, '')
    .replace(/```[^\n]*\n[\s\S]*?```|~~~[^\n]*\n[\s\S]*?~~~/g, '');
  prose = prose.replace(/\[[^\]\n]*\]\((<[^>\n]+>|[^\s)]+)\)/g, (_match, target: string) => {
    add(target.startsWith('<') ? target.slice(1, -1) : target);
    return '';
  });
  prose = prose.replace(/(?<!`)`([^`\n]+)`(?!`)/g, (_match, target: string) => {
    add(target);
    return '';
  });
  const plainPath =
    /(?<![^\s([{])(?:file:\/\/|~[\\/]|\.{1,2}[\\/]|[a-z]:[\\/]|\/|\\\\)[^\s)\]}\x60"'<>]+\.[a-z\d]{1,12}(?::\d+|#L\d+|%[^\s)\]}\x60"'<>.,!?;]*)?(?=$|[\s)\]},;]|[.!?](?=$|[\s)\]},;]))/gi;
  for (const match of prose.matchAll(plainPathPattern ?? plainPath)) add(match[0]);
  return [...paths];
}

function buildIndex(
  messages: readonly Message[],
  sessionId: string,
  workingDir?: string
): PathIndex {
  const paths: KnownPath[] = [];
  const byBasename = new Map<string, KnownPath[]>();
  const seen = new Set<string>();
  const calls = new Map<
    string,
    { name: string; arguments: unknown; metadata?: Record<string, unknown> }
  >();
  const add = (path: string, afterMessage: number) => {
    if (seen.has(path)) return;
    seen.add(path);
    const entry = { path, afterMessage };
    paths.push(entry);
    const name = localFileBasename(path);
    const matching = byBasename.get(name) ?? [];
    matching.push(entry);
    byBasename.set(name, matching);
  };

  messages.forEach((message, index) => {
    if (!localOrigin(message, sessionId)) return;
    // Read once: a message that arrives without content indexes nothing, and
    // `getTextContent` reads the same field without a guard of its own.
    const contents = message.content ?? [];
    if (message.role === 'assistant' && message.metadata?.userVisible) {
      const text = contents.length ? proseOnly(getTextContent(message)) : '';
      for (const path of referencedFilePaths(text, workingDir)) add(path, index);
      for (const content of contents) {
        if (content.type !== 'toolRequest') continue;
        const call = content.toolCall as {
          status?: string;
          value?: { name?: string; arguments?: unknown };
        };
        if (call.status === 'success' && typeof call.value?.name === 'string') {
          calls.set(content.id, {
            name: call.value.name,
            arguments: call.value.arguments,
            metadata: content.metadata,
          });
        }
      }
    }

    for (const content of contents) {
      if (content.type !== 'toolResponse') continue;
      const call = calls.get(content.id);
      if (!call) continue;
      calls.delete(content.id);
      for (const path of fileArtifactPathsFromSuccessfulToolCall(
        call.name,
        call.arguments,
        workingDir,
        content.toolResult,
        call.metadata,
        content.metadata
      )) {
        add(path, index);
      }
    }
  });
  return { paths, byBasename };
}

function indexForMessages(
  messages: readonly Message[],
  sessionId: string,
  workingDir?: string
): ProvenanceIndex {
  let cached = provenanceCache.get(messages);
  if (!cached || cached.sessionId !== sessionId || cached.workingDir !== workingDir) {
    cached = { sessionId, workingDir, ...buildIndex(messages, sessionId, workingDir) };
    provenanceCache.set(messages, cached);
  }
  return cached;
}

export function filePathsBeforeMessage(
  messages: readonly Message[],
  messageIndex: number,
  sessionId: string,
  workingDir?: string
): string[] {
  return indexForMessages(messages, sessionId, workingDir)
    .paths.filter(({ afterMessage }) => afterMessage < messageIndex)
    .map(({ path }) => path);
}

export function filePathLookupBeforeMessage(
  messages: readonly Message[],
  messageIndex: number,
  sessionId: string,
  workingDir?: string
): (basename: string) => readonly string[] {
  const index = indexForMessages(messages, sessionId, workingDir);
  return (basename) =>
    (index.byBasename.get(basename) ?? [])
      .filter(({ afterMessage }) => afterMessage < messageIndex)
      .map(({ path }) => path);
}

/**
 * The lookup `filePathLookupBeforeMessage` answers with, built from the paths it would answer
 * from (`filePathsBeforeMessage`). A caller that must hand MarkdownContent a referentially STABLE
 * lookup keys a memo on those paths and builds the lookup here, because the index behind
 * `filePathLookupBeforeMessage` is rebuilt for every new `messages` array, which is every
 * streamed chunk (see `BioRouterMessage`).
 */
export function filePathLookupFromPaths(
  paths: readonly string[]
): (basename: string) => readonly string[] {
  const byBasename = new Map<string, string[]>();
  for (const path of paths) {
    const name = localFileBasename(path);
    const matching = byBasename.get(name) ?? [];
    matching.push(path);
    byBasename.set(name, matching);
  }
  return (basename) => byBasename.get(basename) ?? [];
}
