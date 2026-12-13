import { describe, expect, it } from 'vitest';
import { figurePreview } from './figurePreview';
import { foldMessages } from './engine';
import { CATALOG_ID, VERSION } from './protocol';

const surfaceId = '8c00e805-3589-4e4e-9060-a4294fc2ea55';
const surfaceUri = 'ui://biorouter/a2ui/' + surfaceId;
function surfaces(kind: string) {
  return foldMessages([
    {
      version: VERSION,
      createSurface: {
        surfaceId,
        catalogId: CATALOG_ID,
        components: [
          { id: 'root', component: 'Figure', kind, title: 'Test plot', summary: 'Sample plot.' },
        ],
      },
    },
  ]);
}

function preview(kind: string, address: string, data: unknown) {
  return figurePreview(surfaces(kind), {
    surfaceUri,
    artifactUri: 'ui://' + address,
    args: { kind, data },
  });
}

describe('classic plot previews', () => {
  it.each([
    ['histogram', 'histogram/chart', { values: [0, 1, 2, 3] }, 'Histogram'],
    [
      'heatmap',
      'heatmap/chart',
      { xLabels: ['Day'], yLabels: ['North'], values: [[5]] },
      'Heatmap',
    ],
    [
      'kaplan_meier',
      'kaplanmeier/chart',
      {
        groups: [
          {
            label: 'North',
            points: [
              { time: 0, survival: 1 },
              { time: 1, survival: 0.75 },
            ],
          },
        ],
      },
      'KaplanMeierPlot',
    ],
    [
      'network',
      'network/graph',
      { nodes: [{ id: 'A' }, { id: 'B' }], links: [{ source: 'A', target: 'B', value: 2 }] },
      'NetworkGraph',
    ],
    [
      'volcano',
      'volcano/chart',
      { points: [{ label: 'A', log2fc: 2, negLog10P: 3 }] },
      'VolcanoPlot',
    ],
    [
      'manhattan',
      'manhattan/chart',
      { points: [{ label: 'A', chrom: '1', pos: 2, negLog10P: 3 }] },
      'ManhattanPlot',
    ],
    [
      'chart',
      'scatter/chart',
      { type: 'scatter', datasets: [{ label: 'Sample', data: [{ x: 1, y: 2 }] }] },
      'ScatterPlot',
    ],
    [
      'chart',
      'line/chart',
      { type: 'line', labels: ['Day'], datasets: [{ label: 'Sample', data: [2] }] },
      'LineChart',
    ],
    [
      'chart',
      'bar/chart',
      { type: 'bar', labels: ['Day'], datasets: [{ label: 'Sample', data: [2] }] },
      'BarChart',
    ],
  ] as const)('maps %s to a native chart (%s)', (kind, uri, data, component) => {
    expect(preview(kind, uri, data)?.component).toBe(component);
  });
  it('keeps the units, visible labels and chosen threshold without passing arbitrary extra data', () => {
    expect(
      preview('volcano', 'volcano/chart', {
        points: [{ label: 'A', log2fc: -2, negLog10P: 3, hidden: 5 }],
        fcThreshold: 2,
        pThreshold: 2,
      })
    ).toEqual({
      id: 'root',
      component: 'VolcanoPlot',
      foldChangeThreshold: 2,
      pThreshold: 0.01,
      points: [{ label: 'A', log2FoldChange: -2, pValue: 0.001 }],
    });
    expect(
      preview('chart', 'line/chart', {
        type: 'line',
        xAxisLabel: 'Day',
        labels: ['Mon'],
        datasets: [{ label: 'North', data: [2], private: 'not shown' }],
      })
    ).toEqual({
      id: 'root',
      component: 'LineChart',
      caption: 'X · Day',
      points: [{ x: 1, y: 2, label: 'Mon', series: 'North' }],
    });
  });
  it('rejects mismatches, unsafe payloads and unsupported encodings', () => {
    expect(preview('histogram', 'line/chart', { values: [1] })).toBeUndefined();
    expect(preview('histogram', 'histogram/chart', { values: [1], bins: 1.5 })).toBeUndefined();
    expect(
      preview('histogram', 'histogram/chart', { values: new Array(10001).fill(0) })
    ).toBeUndefined();
    expect(
      preview('histogram', 'histogram/chart', { values: [1], title: '<script>unsafe</script>' })
    ).toBeUndefined();
    expect(
      preview('heatmap', 'heatmap/chart', { xLabels: ['A'], yLabels: ['B'], values: [[0, 1]] })
    ).toBeUndefined();
    expect(
      preview('heatmap', 'heatmap/chart', {
        xLabels: ['A'],
        yLabels: ['B'],
        values: { '@path': '/private' },
      })
    ).toBeUndefined();
    expect(
      preview('volcano', 'volcano/chart', { points: [{ log2fc: 1, negLog10P: 1000 }] })
    ).toBeUndefined();
    expect(preview('donut', 'donut/chart', { values: [3] })).toBeUndefined();
    expect(
      figurePreview(surfaces('histogram'), {
        surfaceUri: surfaceUri + 'x',
        artifactUri: 'ui://histogram/chart',
        args: { kind: 'histogram', data: { values: [1] } },
      })
    ).toBeUndefined();
  });
});
