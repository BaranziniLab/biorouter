import { useState, type ComponentType, type ReactNode } from 'react';
import { Button } from '../components/ui/button';
import { ViewInteraction, useViewState } from './viewInteraction';
import { A2UIFrame } from './A2UIFrame';
import type { Draft } from './SurfaceControls';
import type { Component, ScientificProps } from './protocol';
import { LineChart, BarChart, ScatterPlot, Histogram } from './science/Charts';
import { DataFrameViewer, ParameterForm, CodePreview, ArtifactViewer } from './science/DataTools';
import { Heatmap, NetworkGraph, PipelineGraph } from './science/GraphPlots';
import { VolcanoPlot, ManhattanPlot, KaplanMeierPlot } from './science/StatPlots';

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
  ['ParameterForm', ['Parameters', ParameterForm]],
  ['CodePreview', ['Code preview', CodePreview]],
  ['ArtifactViewer', ['Artifact preview', ArtifactViewer]],
]);

interface ScientificViewProps {
  item: Component;
  figure?: ReactNode;
  preview?: Component;
  draft?: Draft;
  review?: ReactNode;
}

export function ScientificView(props: ScientificViewProps) {
  const { item, draft, preview } = props;
  const [shown, setShown] = useState<Component>();
  const active = preview && shown === preview ? preview : undefined;
  const chart = active ?? item;
  const title = (item.title as string | undefined) ?? views.get(item.component)?.[0] ?? 'Figure';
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
              view: chart.component,
              selection: Object.keys(selection).length ? selection : { excerpt: text },
              viewState,
            },
            'review'
          );
        })
      }
    >
      <Frame
        {...props}
        item={chart}
        title={title}
        toggle={
          preview && (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              aria-expanded={!!active}
              onClick={() => setShown(active ? undefined : preview)}
            >
              {active ? 'Hide chart' : 'Show chart in chat'}
            </Button>
          )
        }
      >
        {props.figure}
        {item.component === 'Figure' && (
          <p className="br-a2ui-text" dir="auto">
            {item.summary as string}
          </p>
        )}
      </Frame>
    </ViewInteraction>
  );
}

function Frame({
  item,
  children,
  draft,
  title,
  review,
  toggle,
}: ScientificViewProps & { title: string; children: ReactNode; toggle: ReactNode }) {
  const current = useViewState();
  const view = views.get(item.component);
  if (!view && item.component !== 'Figure')
    return <p className="br-a2ui-fallback">This view is unavailable.</p>;
  const View = view?.[1];
  const caption = item.caption as string | undefined;
  const context = () => ({ title, view: item.component, viewState: current() });
  return (
    <A2UIFrame
      title={title}
      caption={caption}
      onAsk={draft && (() => draft('Can you explain “' + title + '”?', 'ask', context(), 'review'))}
      onAskCaption={
        draft && caption
          ? () =>
              draft('Can you explain the caption for “' + title + '”?', 'askCaption', {
                ...context(),
                caption,
              })
          : undefined
      }
    >
      {toggle}
      {View && (
        <View
          component={item}
          readOnly={!draft}
          ask={(question, selection) =>
            draft?.(question, 'ask', { ...context(), selection: selection ?? {} })
          }
        />
      )}
      {children}
      {review}
    </A2UIFrame>
  );
}
