import { useContext, useMemo, useState } from 'react';
import { answerData, askFromJsonSchema } from '../a2ui/ask/fromJsonSchema';
import { hasFreeWords, wordsByField } from '../a2ui/ask/answerWords';
import { answerFailureText } from '../a2ui/ask/answerFailure';
import { AskBlock } from '../a2ui/ask/AskBlock';
import type { Answer, Ask } from '../a2ui/ask/types';
import { AskStateContext, useAskPane } from '../a2ui/askPane';
import { foldMessages, parseMessages, resolveComponents } from '../a2ui/engine';
import type { Prompt } from '../a2ui/protocol';
import { surfaceAsk } from '../a2ui/surfaceAsk';
import { SurfaceView, type Asking } from '../a2ui/SurfaceView';
import type { ActionRequiredData } from '../api';
import { describeRequestFailure } from '../utils/conversionUtils';
import { isBrowserSurface } from '../utils/surface';
import type { ArtifactSource } from './artifacts/artifactTypes';
import { extensionDisplayName } from './settings/extensions/extensionDisplayName';

interface ElicitationRequestProps {
  request: Extract<ActionRequiredData, { actionType: 'elicitation' }>;
  /** The agent went on without an answer, because the person passed it (`wasSkipped`). */
  skipped?: boolean;
  onPrompt?: Prompt;
  onOpenArtifact?: (artifact: ArtifactSource) => void;
}

/** The view Biorouter's own question came with. Without one that asks, it is read from its schema. */
function viewsFrom(source: string | undefined) {
  if (!source) return undefined;
  try {
    const views = foldMessages(parseMessages(source));
    return views.some((view) => surfaceAsk(resolveComponents(view))) ? views : undefined;
  } catch {
    return undefined;
  }
}

/**
 * A question a tool asked while the agent works. One of Biorouter's own is the same block as a
 * question in an answer, and once the agent has gone on it can still be answered as a message. One
 * from another server says which extension asks, and only that call can take the answer.
 */
export default function ElicitationRequest({
  request,
  skipped,
  onPrompt,
  onOpenArtifact,
}: ElicitationRequestProps) {
  const { id, message, requested_schema: schema, server, surface } = request;
  const pane = useAskPane();
  const standing = useContext(AskStateContext);
  const [error, setError] = useState('');
  const source = surface ? JSON.stringify(surface) : undefined;
  const views = useMemo(() => viewsFrom(source), [source]);
  const form = useMemo(
    () => ({
      ...askFromJsonSchema(message, schema, server ? extensionDisplayName(server) : undefined),
      key: id,
    }),
    [id, message, schema, server]
  );

  // The page `biorouter serve` opens cannot end a wait, so there the question waits for the reply.
  const now = standing === 'waiting' && isBrowserSurface() ? 'soon' : standing;
  const state = pane && (views || now === 'waiting') ? now : 'closed';

  /** Says what went wrong. The question keeps what was filled in and can be sent again. */
  const attempt = async <T,>(run: () => Promise<T>): Promise<T> => {
    setError('');
    try {
      return await run();
    } catch (failure) {
      // One sentence for the person; the whole failure, with its fields, for whoever debugs it.
      setError(answerFailureText(failure));
      console.warn('An answer to a question did not arrive:', describeRequestFailure(failure));
      throw failure;
    }
  };
  const asking: Asking = {
    state,
    host: pane?.host,
    skipped,
    draft: (words) => pane?.edit(words),
    skip: () => attempt(async () => pane?.skip(id)),
    send(words: string, answer: Answer, ask: Ask) {
      if (!pane) return false;
      if (state === 'open') return pane.send(words, ask.key);
      return attempt(() =>
        hasFreeWords(ask, answer)
          ? pane.say(id, words)
          : pane.answer(id, views ? wordsByField(ask, answer) : answerData(ask, answer), words)
      );
    },
  };
  return (
    <div className="biorouter-message-content text-body">
      {views ? (
        views.map((view) => (
          <SurfaceView
            key={view.surfaceId}
            surface={view}
            asking={asking}
            onPrompt={onPrompt}
            viewKey={id}
            onOpenArtifact={onOpenArtifact}
          />
        ))
      ) : (
        <div className="br-a2ui not-prose">
          <AskBlock
            ask={form}
            {...asking}
            send={(words, answer) => asking.send(words, answer, form)}
          />
        </div>
      )}
      {error && state !== 'closed' && (
        <p role="alert" className="text-supporting text-text-danger">
          {error}
        </p>
      )}
    </div>
  );
}
