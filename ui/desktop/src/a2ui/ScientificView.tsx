import {
  createContext,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from 'react';
import {
  ArtifactActions,
  FigureSlotContext,
  type FigureControls,
  type FigureSlot,
} from '../components/artifacts/ArtifactActions';
import {
  copyArtifact,
  copyText,
  viewCopyKind,
  viewText,
} from '../components/artifacts/copyArtifact';
import { canSavePictures, savePicture } from '../components/artifacts/figureFile';
import { A2UIFrame } from './A2UIFrame';
import { forgetFigure, type AskedFigure } from './composerDraft';
import { LOOK_NOT_SAVED, useFigureLooks, type KeptFigure } from './figureLooks';
import { FigurePlaceContext } from './figurePlace';
import type { Component, ScientificProps } from './protocol';
import { barsShown, LineChart, BarChart, ScatterPlot, Histogram } from './science/Charts';
import { DataFrameViewer, CodePreview, ArtifactViewer } from './science/DataTools';
import { FigureLookContext } from './science/figureStyle';
import { Heatmap, NetworkGraph, PipelineGraph } from './science/GraphPlots';
import { VolcanoPlot, ManhattanPlot, KaplanMeierPlot } from './science/StatPlots';
import { offeredLooks, useLook } from './science/useLook';
import type { Draft } from './SurfaceControls';
import {
  FigureHostContext,
  ViewInteraction,
  useViewState,
  type FigureHandle,
} from './viewInteraction';

const views = new Map<string, [string, ComponentType<ScientificProps>]>([
  ['LineChart', ['Line chart', LineChart]],
  ['BarChart', ['Bar chart', BarChart]],
  ['ScatterPlot', ['Scatter plot', ScatterPlot]],
  ['Histogram', ['Histogram', Histogram]],
  ['VolcanoPlot', ['Volcano plot', VolcanoPlot]],
  ['ManhattanPlot', ['Manhattan plot', ManhattanPlot]],
  ['KaplanMeierPlot', ['Kaplan–Meier plot', KaplanMeierPlot]],
  ['Heatmap', ['Heatmap', Heatmap]],
  ['NetworkGraph', ['Network graph', NetworkGraph]],
  ['PipelineGraph', ['Pipeline', PipelineGraph]],
  ['DataFrameViewer', ['Data table', DataFrameViewer]],
  ['CodePreview', ['Code preview', CodePreview]],
  ['ArtifactViewer', ['Artifact preview', ArtifactViewer]],
]);

export const viewTitle = (item: Component) =>
  (item.title as string | undefined) ?? views.get(item.component)?.[0] ?? 'Figure';

/** What the host knows about the page it puts in a figure's place, and the surface does not. */
export interface HostFigure {
  /** The page prints its own title, because none came with it. */
  ownTitle: boolean;
  /** A version a newer one replaced: it can be looked at and copied, nothing else. */
  earlier: boolean;
  /** Where the looks a person picks for it are kept. */
  kept?: KeptFigure;
}
export const HostFigureContext = createContext<HostFigure | null>(null);

interface ScientificViewProps {
  item: Component;
  figure?: ReactNode;
  draft?: Draft;
  review?: ReactNode;
  /** Opens the composer on this figure. A live chat only. */
  onAsk?: (figure: AskedFigure) => void;
  /** Opens a view the app draws in the side panel. A page opens itself. */
  onOpen?: () => void;
  /** A row of controls moves it. */
  moves?: boolean;
}

export function ScientificView(props: ScientificViewProps) {
  const { item, draft } = props;
  const title = viewTitle(item);
  return (
    <ViewInteraction
      title={title}
      onAsk={
        draft &&
        ((text, selection, viewState) => {
          draft(
            'Can you explain this selection?',
            'ask',
            {
              title,
              view: item.component,
              selection: Object.keys(selection).length ? selection : { excerpt: text },
              viewState,
            },
            'review'
          );
        })
      }
    >
      <Frame {...props} title={title} />
    </ViewInteraction>
  );
}

function Frame(props: ScientificViewProps & { title: string }) {
  const { item, figure } = props;
  const id = useId();
  const host = useContext(HostFigureContext);
  const { quick, waiting, unsaved } = useFigureLooks(
    id,
    figure ? host?.kept : undefined,
    host?.earlier
  );
  useEffect(() => () => forgetFigure(id), [id]);
  if (!views.has(item.component) && item.component !== 'Figure')
    return <p className="br-a2ui-fallback">This view is unavailable.</p>;
  return (
    <FigureLookContext.Provider value={quick}>
      <Block {...props} id={id} quick={quick} waiting={waiting} unsaved={unsaved} />
    </FigureLookContext.Provider>
  );
}

function Block({
  id,
  quick,
  waiting,
  unsaved,
  item,
  title,
  figure,
  draft,
  review,
  onAsk,
  onOpen,
  moves,
}: ScientificViewProps & {
  title: string;
  id: string;
  quick: FigureSlot['quick'];
  waiting: boolean;
  /** The chat did not keep the looks on screen. */
  unsaved: boolean;
}) {
  const current = useViewState();
  const host = useContext(HostFigureContext);
  const place = useContext(FigurePlaceContext);
  const body = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState<FigureControls | null>(null);
  const [chart, setChart] = useState<FigureHandle | null>(null);
  const { figure: style, look } = useLook(item);
  const View = views.get(item.component)?.[1];
  const summary = typeof item.summary === 'string' ? item.summary : undefined;
  const slot = useMemo<FigureSlot>(
    () => ({
      publish: setPage,
      description: summary === title ? undefined : summary,
      quick,
      waiting,
    }),
    [summary, title, quick, waiting]
  );
  const context = () => ({ title, view: item.component, viewState: current() });

  // The side panel has a bar of its own.
  const hasRow = place === 'chat';
  const earlier = !!figure && host?.earlier === true;
  const controls: FigureControls | null = figure
    ? page
    : chart && {
        state: {
          can: canSavePictures() ? ['table', 'copy', 'png'] : ['table', 'copy'],
          shows: chart.shows,
          zoomed: chart.zoomed,
        },
        do: (what) => chart.do(what),
        data: () => Promise.resolve(chart.data()),
        save: () => (body.current ? savePicture(body.current, title) : Promise.resolve(false)),
        looks: offeredLooks(item, style),
      };
  const copyKind = figure || View ? viewCopyKind(item.component) : 'text';
  const data = controls?.data;
  const words = () => viewText(item, title);
  async function copy() {
    if (copyKind === 'picture')
      return body.current
        ? copyArtifact({ kind: 'picture', body: body.current, text: words })
        : false;
    return copyText((await data?.()) || words());
  }
  const open = figure ? page?.open : onOpen;
  const actions = hasRow && (
    <ArtifactActions
      title={title}
      copyKind={copyKind}
      copy={copy}
      {...(!earlier && {
        onAsk:
          onAsk &&
          (() =>
            onAsk({
              id,
              title,
              looks: controls?.looks ?? [],
              table: item.component === 'DataFrameViewer',
            })),
        onOpen: open,
        state: controls?.state,
        do: controls?.do,
        copyData:
          copyKind === 'picture' && data ? async () => copyText((await data()) ?? '') : undefined,
        save: controls?.save,
      })}
    />
  );
  const titleSize = style.core.titleSize(720);
  const asked = look.on
    ? look.style<{ size: number; color?: string }>('title', null, { size: titleSize })
    : undefined;
  return (
    <A2UIFrame
      title={title}
      titleHidden={!!figure && host?.ownTitle === true}
      titleStyle={
        asked && {
          color: asked.color,
          fontSize: `calc(var(--title-size) * ${asked.size / titleSize})`,
        }
      }
      caption={[item.caption, barsShown(item)].filter(Boolean).join(' · ') || undefined}
      bodyRef={body}
      actions={actions}
    >
      {View && (
        <FigureHostContext.Provider value={hasRow ? setChart : null}>
          <View
            component={item}
            readOnly={!draft}
            moves={moves}
            ask={(question, selection) =>
              draft?.(question, 'ask', { ...context(), selection: selection ?? {} })
            }
          />
        </FigureHostContext.Provider>
      )}
      {figure && <FigureSlotContext.Provider value={slot}>{figure}</FigureSlotContext.Provider>}
      {/* Said once, beside the figure, for as long as the look on screen is not the chat's. */}
      {figure && unsaved && (
        <p role="status" className="text-supporting text-text-muted">
          {LOOK_NOT_SAVED}
        </p>
      )}
      {item.component === 'Figure' && !figure && (
        <p className="br-a2ui-text" dir="auto">
          {summary}
        </p>
      )}
      {review}
    </A2UIFrame>
  );
}
