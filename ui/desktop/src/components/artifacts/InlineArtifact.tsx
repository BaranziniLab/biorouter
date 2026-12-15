import {
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react';
import figureStyle from '../../../../../crates/biorouter-mcp/src/autovisualiser/figure/figure-style.json';
import { draftedByFigure } from '../../a2ui/composerDraft';
import { isReport } from '../../a2ui/hostFigure';
import type { Prompt } from '../../a2ui/protocol';
import { useThemeFamily } from '../../contexts/ThemeContext';
import { hasSelectedText } from '../../utils/previewTextSelection';
import { QuotedTextSelection, useTextSelection } from '../QuotedTextSelection';
import { Button } from '../ui/button';
import { FigureSlotContext, useWidth } from './ArtifactActions';
import { useArtifactChat } from './ArtifactChatContext';
import { ArtifactFrame, type ArtifactFrameHandle } from './ArtifactFrame';
import { artifactKey } from './artifactIdentity';
import type { ArtifactSource, HtmlArtifact } from './artifactTypes';
import { canSavePictures, saveFigure } from './figureFile';
import { frameRuntime } from './frameDocument';
import type { ArtifactRenderError, FigureState, ReportCut } from './frameMessages';
import {
  CUT_HEIGHT,
  expectedHeight,
  rememberedHeight,
  rememberHeight,
  reportCut,
  TALLEST_WHOLE,
  watchFrame,
} from './liveFrames';
import { PreviewSkeleton } from './panel/panelControls';
import { QUICK_LOOKS } from './quickLooks';
import './preview-panel.css';
import './inline-artifact.css';

export interface InlineArtifactProps {
  source: HtmlArtifact;
  callId: string;
  /** The chat a quotation from the figure goes to. */
  sessionId?: string;
  /** A version a newer one replaced: it is only looked at. */
  earlier?: boolean;
  /** The block around it prints the title. */
  hideTitle: boolean;
  onOpenArtifact: (artifact: ArtifactSource) => void;
  /** A live chat only. */
  onPrompt?: Prompt;
  onVisible?: (visible: boolean) => void;
}

/** A figure's document keeps this much free at its rim. */
const RIM = 8;
/** The line under a cut report: its button and the space over it. */
const FOOT = 40;

/** The versions that already said they could not be drawn. Each says it once. */
const reported = new Set<string>();

/**
 * The place of one page in an answer (artifacts.md 3.2, 3.3): it always has the figure's height,
 * and a frame while the figure is near what a person reads.
 */
export function InlineArtifact({
  source,
  callId,
  sessionId,
  earlier = false,
  hideTitle,
  onOpenArtifact,
  onPrompt,
  onVisible,
}: InlineArtifactProps) {
  const box = useRef<HTMLDivElement>(null);
  const frame = useRef<ArtifactFrameHandle>(null);
  const width = useWidth(box);
  const slot = useContext(FigureSlotContext);
  const chat = useArtifactChat();
  const family = useThemeFamily();
  const [live, setLive] = useState(false);
  const [visible, setVisible] = useState(false);
  const [painted, setPainted] = useState(false);
  const [measured, setMeasured] = useState<number>();
  const [cuts, setCuts] = useState<readonly ReportCut[]>();
  const [whole, setWhole] = useState(false);
  const [state, setState] = useState<FigureState>();

  const key = artifactKey(source);
  const version = `${key}@${callId}`;
  const runtime = useMemo(() => frameRuntime(source.html), [source.html]);
  const report = isReport(source);
  const rim = runtime === 'figure' ? RIM : 0;
  const known = rememberedHeight(version, width) ?? rememberedHeight(key, width);
  const intrinsic =
    measured ??
    known?.height ??
    expectedHeight({ kind: source.figure, report }, width, figureStyle.size);
  const tall = intrinsic > TALLEST_WHOLE && !whole;
  // A report says where its figures end, and is cut there. Any other page is cut where it falls.
  const places = report ? (cuts ?? known?.cuts) : undefined;
  const under = tall && places?.length ? reportCut(places, intrinsic) : null;
  const blind = tall && !places?.length;
  const cut = blind || !!under;

  const quick = slot?.quick;
  const changed = state?.shows === 'table' || state?.zoomed === true;
  const now = useRef({ changed, onVisible });
  now.current = { changed, onVisible };
  const selected = useRef(false);
  useEffect(() => {
    if (!box.current) return;
    return watchFrame({
      box: box.current,
      held: () =>
        now.current.changed || selected.current || !!frame.current?.frame?.matches(':focus'),
      setLive(next) {
        setLive(next);
        if (next) return;
        setPainted(false);
        selected.current = false;
        // A figure that is drawn again starts as it was given.
        setState((known) => known && { ...known, shows: 'plot', zoomed: false });
      },
      setVisible(next) {
        setVisible(next);
        now.current.onVisible?.(next);
      },
    });
  }, []);
  useEffect(() => {
    const element = box.current;
    if (!element || !live) return;
    // A frame's load is heard on the way down only.
    const done = () => setPainted(true);
    element.addEventListener('load', done, true);
    return () => element.removeEventListener('load', done, true);
  }, [live]);

  const open = useRef(() => {});
  open.current = () => onOpenArtifact(source);
  const publish = slot?.publish;
  const savable = canSavePictures();
  useLayoutEffect(() => {
    if (!publish) return;
    const can = state
      ? state.can.filter((word) => savable || (word !== 'svg' && word !== 'png'))
      : savable && !cut
        ? (['png'] as const)
        : [];
    publish({
      state: {
        can: [...can],
        shows: state?.shows ?? 'plot',
        zoomed: state?.zoomed ?? false,
      },
      do: (what) => frame.current?.figureDo(what),
      data: () => frame.current?.figureFile('copy') ?? Promise.resolve(null),
      save: (kind) =>
        box.current
          ? saveFigure({
              artifactKey: key,
              html: source.html,
              title: source.title,
              family,
              quick,
              kind,
              draws: state?.can.includes(kind) === true,
              body: box.current,
            })
          : Promise.resolve(false),
      open: () => open.current(),
      looks: runtime === 'figure' ? (state?.looks ?? QUICK_LOOKS) : [],
    });
  }, [publish, state, cut, savable, key, source.html, source.title, family, quick, runtime]);
  useEffect(() => () => publish?.(null), [publish]);

  // The rest of a report opens under what is read. A list at its end follows what grows there, and
  // stays where it is once it was scrolled: two pixels, as one is taken for the list's own move.
  useLayoutEffect(() => {
    const list = box.current?.closest<HTMLElement>('[data-radix-scroll-area-viewport]');
    if (whole && list) list.scrollTop += list.scrollTop > 2 ? -2 : 2;
  }, [whole]);
  const openRest = () => {
    setWhole(true);
    frame.current?.frame?.focus({ preventScroll: true });
  };
  const remember = (height: number, at = places) => {
    if (!box.current) return;
    rememberHeight(version, box.current.clientWidth, height, at);
    rememberHeight(key, box.current.clientWidth, height, at);
  };

  const onRenderError = chat?.onRenderError;
  const page = live && !slot?.waiting && (
    <ArtifactFrame
      ref={frame}
      artifactKey={key}
      title={source.title}
      html={source.html}
      place="chat"
      hideTitle={hideTitle}
      description={slot?.description}
      quickLook={quick}
      onHeight={(px) => {
        const height = Math.ceil(px);
        setMeasured(height);
        remember(height);
      }}
      onCuts={
        report
          ? (next) => {
              setCuts(next);
              if (measured) remember(measured, next);
            }
          : undefined
      }
      onFigureState={setState}
      onError={
        earlier || !onRenderError
          ? undefined
          : (error: ArtifactRenderError) => {
              if (reported.has(version)) return;
              reported.add(version);
              onRenderError({ ...error, artifactKey: key, artifactId: source.id, callId });
            }
      }
      onDraft={
        earlier || report || !onPrompt
          ? undefined
          : (text) => draftedByFigure(onPrompt, key, source.title, text)
      }
    />
  );
  const shown = under ? under.at : blind ? CUT_HEIGHT : intrinsic;
  return (
    <div
      ref={box}
      className="br-inline-artifact"
      data-inline-artifact={key}
      data-rim={rim ? '' : undefined}
      data-cut={blind ? '' : undefined}
      data-empty={live ? undefined : ''}
      style={{ height: blind ? shown : shown - rim + (under ? FOOT : 0) }}
      onClick={blind ? () => onOpenArtifact(source) : undefined}
    >
      {visible && !painted && (
        <div className="br-inline-artifact__wait">
          <PreviewSkeleton />
        </div>
      )}
      {page && (
        <SelectableFrame
          source={source}
          sourceKey={version}
          sessionId={sessionId}
          readOnly={earlier || !onPrompt || !sessionId}
          selected={selected}
          height={shown}
          inert={blind}
        >
          {page}
        </SelectableFrame>
      )}
      {blind && (
        <div className="br-inline-artifact__foot">
          <Button type="button" variant="secondary" size="sm">
            Open in the side panel
          </Button>
        </div>
      )}
      {under && (
        <div className="br-inline-artifact__more">
          <Button type="button" variant="secondary" size="sm" onClick={openRest}>
            {under.hidden
              ? `Show ${under.hidden} more ${under.hidden === 1 ? 'figure' : 'figures'}`
              : 'Show the rest'}
          </Button>
        </div>
      )}
    </div>
  );
}

/**
 * The frame, with the menu of the words selected in it (artifacts.md 3.6). A right click in a page
 * never reaches the app: the page reports it, and the menu opens here as it does in the side panel.
 */
function SelectableFrame({
  source,
  sourceKey,
  sessionId = '',
  readOnly,
  selected,
  height,
  inert,
  children,
}: {
  source: HtmlArtifact;
  sourceKey: string;
  sessionId?: string;
  readOnly: boolean;
  selected: RefObject<boolean>;
  height: number;
  inert: boolean;
  children: ReactNode;
}) {
  const root = useRef<HTMLDivElement>(null);
  const selection = useTextSelection(root, sourceKey);
  selected.current = hasSelectedText(selection.text);
  return (
    <QuotedTextSelection
      source={{ sessionId, title: source.title }}
      sourceKey={sourceKey}
      selection={selection}
      readOnly={readOnly}
    >
      <div ref={root} data-artifact-frame="" data-preview-open="true">
        <div
          data-preview-layer="current"
          data-preview-zoom="100"
          className="br-inline-artifact__page"
          style={{ height }}
          inert={inert}
        >
          {children}
        </div>
      </div>
    </QuotedTextSelection>
  );
}
