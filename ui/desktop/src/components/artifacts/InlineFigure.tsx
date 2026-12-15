import { useCallback, useId, useMemo, useRef, useState } from 'react';
import { figureSurface } from '../../a2ui/Answer';
import { hostFigureSurface } from '../../a2ui/hostFigure';
import type { Prompt } from '../../a2ui/protocol';
import { HostFigureContext } from '../../a2ui/ScientificView';
import { SurfaceView } from '../../a2ui/SurfaceView';
import { useArtifactStatus } from './ArtifactChatContext';
import { artifactKey } from './artifactIdentity';
import type { ArtifactSource, HtmlArtifact } from './artifactTypes';
import { InlineArtifact } from './InlineArtifact';
import './inline-artifact.css';

export interface InlineFigureProps {
  source: HtmlArtifact;
  callId: string;
  sessionId?: string;
  /** The view the built-in figure tools put beside their page: its title, caption and words. */
  surface?: string;
  /** Who made the page, when Biorouter did not. */
  from?: string;
  onOpenArtifact: (artifact: ArtifactSource) => void;
  /** A live chat only. */
  onPrompt?: Prompt;
}

/**
 * A figure in the answer: the newest version of it drawn where it was made, and every version
 * before that as one line (artifacts.md 4.4).
 */
export function InlineFigure({
  source,
  callId,
  sessionId,
  surface,
  from,
  onOpenArtifact,
  onPrompt,
}: InlineFigureProps) {
  const earlier = useArtifactStatus(artifactKey(source), callId) === 'earlier';
  // A figure that is being read stays until it is out of view, and what is read never moves.
  const [seen, setSeen] = useState(false);
  const [shown, setShown] = useState(false);
  const onVisible = useCallback((visible: boolean) => setSeen(visible), []);
  const kept = useRef(!earlier);
  if (earlier && !seen) kept.current = false;
  if (!earlier) kept.current = true;
  const folded = earlier && !kept.current;

  const region = useId();
  const key = artifactKey(source);
  const own = useMemo(() => (surface === undefined ? null : figureSurface(surface)), [surface]);
  const words = useMemo(
    () => own ?? hostFigureSurface({ key, title: source.title, caption: from && `From ${from}` }),
    [own, key, source.title, from]
  );
  const host = useMemo(
    () => ({ ownTitle: !own && !source.titleKnown, earlier }),
    [own, source.titleKnown, earlier]
  );
  const block = (
    <HostFigureContext.Provider value={host}>
      <SurfaceView
        surface={words}
        onPrompt={onPrompt}
        readOnly={!onPrompt}
        figure={
          <InlineArtifact
            source={source}
            callId={callId}
            sessionId={sessionId}
            earlier={earlier}
            hideTitle={!host.ownTitle}
            onOpenArtifact={onOpenArtifact}
            onPrompt={onPrompt}
            onVisible={onVisible}
          />
        }
      />
    </HostFigureContext.Provider>
  );
  if (!folded) return block;
  return (
    <>
      <div className="br-figure-earlier">
        <span>An earlier version</span>
        <button
          type="button"
          aria-expanded={shown}
          aria-controls={shown ? region : undefined}
          aria-label={`${shown ? 'Hide' : 'Show'} the earlier version of ${source.title}`}
          onClick={() => setShown(!shown)}
        >
          {shown ? 'Hide' : 'Show'}
        </button>
      </div>
      {shown && <div id={region}>{block}</div>}
    </>
  );
}
