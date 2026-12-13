import { Fragment, memo, useMemo, type ReactNode } from 'react';
import { answerParts, type Syntax } from './answerText';
import { byteLength, MAX_BYTES, record } from './data';
import { A2UIError, foldMessages, MAX_MESSAGES, MAX_SURFACES, parseMessages } from './engine';
import { compileExpress } from './express';
import { figurePreview, type FigureRequest } from './figurePreview';
import type { Component, Prompt, Surface } from './protocol';
import { SurfaceView } from './SurfaceView';
import './a2ui.css';

type View = { surfaces: Surface[]; messages: number; error?: string };
type Block = { syntax: Syntax; source: string; bytes: number; view: View };
type Part = { markdown: string } | { view: View; closed: boolean };

function failure(error: string): View {
  return { surfaces: [], messages: 0, error };
}

function surfaceContent(surface: Surface) {
  return JSON.stringify([surface.dataModel, ...surface.components]);
}

function decode(source: string, syntax: Syntax, prefix?: View): View {
  try {
    const messages = syntax === 'express' ? compileExpress(source) : parseMessages(source);
    const surfaces = foldMessages(messages);
    // A second surface can arrive in the same block while someone is already
    // interacting with the first one. Preserve only unchanged, still-live IDs.
    if (prefix?.surfaces.length && (prefix.surfaces.length > 1 || surfaces.length > 1)) {
      const live = new Map(prefix.surfaces.map((surface) => [surface.surfaceId, surface]));
      for (const message of messages.slice(prefix.messages)) {
        if (record(message) && record(message.deleteSurface)) {
          live.delete(message.deleteSurface.surfaceId as string);
        }
      }
      for (const [index, surface] of surfaces.entries()) {
        const earlier = live.get(surface.surfaceId);
        if (earlier && surfaceContent(earlier) === surfaceContent(surface)) {
          surfaces[index] = earlier;
        }
      }
    }
    return { surfaces, messages: messages.length };
  } catch (error) {
    // A JSON parser or component error can include part of the original data.
    return failure(
      error instanceof A2UIError ? error.message : 'This view could not be displayed.'
    );
  }
}

// This cache belongs to one mounted answer. Preserve local edits on rerenders
// and skip refolding a prefix until the next line is complete. Each
// fence has its own namespace, even if the author reuses a surface ID.
function createReader() {
  let previous: Block[] = [];
  return (text: string, streaming: boolean): Part[] => {
    const parts: Part[] = [];
    const blocks: Block[] = [];
    let bytes = 0;
    let messages = 0;
    let surfaces = 0;
    let overflow = false;
    let remainder = '';
    for (const part of answerParts(text, streaming)) {
      if (part.kind === 'prose') {
        if (overflow) remainder += part.markdown;
        else parts.push({ markdown: part.markdown });
        continue;
      }
      if (overflow) {
        remainder += '\n';
        continue;
      }

      const { source, syntax, closed } = part;
      const last = previous[blocks.length];
      const cached = last?.syntax === syntax && last.source === source ? last : undefined;
      const size =
        cached?.bytes ?? (source.length > MAX_BYTES ? source.length : byteLength(source));
      bytes += size;
      if (bytes <= MAX_BYTES && blocks.length < MAX_SURFACES) {
        // Blank lines and a split CRLF after a message must not reset
        // controls the reader has already used while the answer streams.
        const prefix = last?.syntax === syntax && source.startsWith(last.source) ? last : undefined;
        const view =
          prefix && /^[ \t\r\n]*$/.test(source.slice(prefix.source.length))
            ? prefix.view
            : decode(source, syntax, prefix?.view);
        messages += view.messages;
        surfaces += view.surfaces.length;
        if (messages <= MAX_MESSAGES && surfaces <= MAX_SURFACES) {
          blocks.push({ syntax, source, bytes: size, view });
          parts.push({ view, closed });
          continue;
        }
      }

      // Emit just one diagnostic, even for a long sequence of empty fences.
      overflow = true;
      parts.push({
        view: failure('This answer exceeds the size or number of supported views.'),
        closed: true,
      });
    }
    previous = blocks;
    if (remainder.trim()) parts.push({ markdown: remainder });
    return parts;
  };
}

function fallback(message: string) {
  return (
    <p className="br-a2ui-fallback" role="status">
      {message}
    </p>
  );
}

const Views = memo(function Views({
  view,
  onPrompt,
  figure,
  preview,
  awaitingClose,
}: {
  view: View;
  awaitingClose?: boolean;
  preview?: Component;
  onPrompt?: Prompt;
  figure?: ReactNode;
}) {
  if (view.error)
    return (
      <>
        {fallback(view.error)}
        {figure}
      </>
    );
  const { surfaces } = view;
  // Only the existing, separately verified resource renderer can provide this
  // slot. A message cannot duplicate it, nest it or point it at another URL.
  const standalone =
    surfaces.length === 1 && surfaces[0].components.get('root')?.component === 'Figure';
  return (
    <>
      {surfaces.map((surface) => (
        <SurfaceView
          key={surface.surfaceId}
          surface={surface}
          readOnly={!onPrompt}
          awaitingClose={awaitingClose}
          onPrompt={onPrompt}
          figure={standalone ? figure : undefined}
          preview={standalone ? preview : undefined}
        />
      ))}
      {!standalone && figure}
    </>
  );
});

interface AnswerProps {
  text: string;
  renderText: (markdown: string, key: string) => ReactNode;
  streaming?: boolean;
  onPrompt?: Prompt;
}

export function A2UIAnswer({ text, renderText, streaming = false, onPrompt }: AnswerProps) {
  const read = useMemo(createReader, []);
  const parts = useMemo(() => read(text, streaming), [read, text, streaming]);
  return (
    <>
      {parts.map((part, i) => {
        const key = String(i);
        let content: ReactNode;
        if ('markdown' in part) content = renderText(part.markdown, key);
        else if (!part.closed && !streaming)
          content = fallback('This view was cut off before it finished.');
        else if (!part.closed && (part.view.error || !part.view.surfaces.length))
          content = fallback('Receiving view…');
        else
          content = (
            <Views
              view={part.view}
              onPrompt={part.closed ? onPrompt : undefined}
              awaitingClose={!part.closed && !!onPrompt}
            />
          );
        return <Fragment key={key}>{content}</Fragment>;
      })}
    </>
  );
}

interface ResourceProps {
  source: string;
  figureRequest?: FigureRequest;
  onPrompt?: Prompt;
  figure?: ReactNode;
}

export function A2UIResource({ source, onPrompt, figure, figureRequest }: ResourceProps) {
  const view = useMemo(() => decode(source, 'json'), [source]);
  const { surfaceUri, artifactUri, args } = figureRequest ?? {};
  const preview = useMemo(
    () =>
      surfaceUri && artifactUri
        ? figurePreview(view.surfaces, { surfaceUri, artifactUri, args })
        : undefined,
    [view, surfaceUri, artifactUri, args]
  );
  return (
    <Views view={view} onPrompt={onPrompt} figure={figure} preview={figure ? preview : undefined} />
  );
}
