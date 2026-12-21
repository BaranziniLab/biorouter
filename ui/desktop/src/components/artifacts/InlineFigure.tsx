import { useCallback, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { figureSurface } from '../../a2ui/Answer';
import { keptFigure } from '../../a2ui/figureLooks';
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

/** As near the end of the list as the list itself follows it (`scroll-area.tsx`). */
const AT_END = 200;

/**
 * Keeps a person's place while the figure in `place` becomes one line. Someone at the end of the
 * chat goes to the new version there. For anyone else what stands under the figure stays where it
 * is, or what stands over it when nothing under it is in view. Measured before; the returned
 * function is called once the line is drawn.
 */
function keepPlace(place: HTMLElement, key: string): () => void {
  const list = place.closest<HTMLElement>('[data-radix-scroll-area-viewport]');
  if (!list) return () => {};
  const end = list.getBoundingClientRect().bottom;
  const drawn = list.querySelectorAll(`[data-inline-artifact="${CSS.escape(key)}"]`);
  const newest = drawn[drawn.length - 1];
  if (newest && !place.contains(newest) && newest.getBoundingClientRect().top <= end + AT_END)
    return () => void (list.scrollTop = list.scrollHeight);
  let under: Element | null = place;
  while (under && under !== list && !under.nextElementSibling) under = under.parentElement;
  const next = under === list ? null : under?.nextElementSibling;
  const at = next?.getBoundingClientRect().top;
  if (!next || at === undefined || at > end) return () => {};
  return () => void (list.scrollTop += next.getBoundingClientRect().top - at);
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
  const key = artifactKey(source);
  const [seen, setSeen] = useState(false);
  const [shown, setShown] = useState(false);
  const onVisible = useCallback((visible: boolean) => setSeen(visible), []);
  // One figure, not two: the old one folds as soon as there is a newer one, and what is read does
  // not move. Only the one the keyboard is in waits until it is out of view.
  const place = useRef<HTMLDivElement>(null);
  const [folded, setFolded] = useState(earlier);
  const held = useRef<(() => void) | null>(null);
  useLayoutEffect(() => {
    if (folded === earlier) return;
    const box = place.current;
    if (earlier && box) {
      if (seen && box.contains(document.activeElement)) return;
      held.current = keepPlace(box, key);
    }
    setFolded(earlier);
  }, [earlier, folded, seen, key]);
  useLayoutEffect(() => {
    held.current?.();
    held.current = null;
  }, [folded]);

  const region = useId();
  const own = useMemo(() => (surface === undefined ? null : figureSurface(surface)), [surface]);
  const words = useMemo(
    () => own ?? hostFigureSurface({ key, title: source.title, caption: from && `From ${from}` }),
    [own, key, source.title, from]
  );
  const root = own?.components.get('root');
  const pageHasTitle = !own && !source.titleKnown;
  const duplicateTitle =
    source.renderedTitle !== undefined &&
    (own
      ? root?.kind === 'vega-lite' && root.title === source.renderedTitle
      : source.title === source.renderedTitle);
  const host = useMemo(
    () => ({
      ownTitle: pageHasTitle || duplicateTitle,
      earlier,
      kept: keptFigure(sessionId, { id: source.id, callId }),
    }),
    [pageHasTitle, duplicateTitle, earlier, sessionId, source.id, callId]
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
            hideTitle={!pageHasTitle}
            onOpenArtifact={onOpenArtifact}
            onPrompt={onPrompt}
            onVisible={onVisible}
          />
        }
      />
    </HostFigureContext.Provider>
  );
  if (!folded) return <div ref={place}>{block}</div>;
  return (
    <div ref={place}>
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
    </div>
  );
}
