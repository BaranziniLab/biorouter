import { check, JsonBudget, record } from './data';
import { foldMessages } from './engine';
import { CATALOG_ID, VERSION, type Component, type Surface } from './protocol';

export interface FigureRequest {
  surfaceUri: string;
  artifactUri: string;
  args: unknown;
}

type Fields = Record<string, unknown>;
const unavailable = 'No matching chart preview.';

function rows(value: unknown, limit = 10_000): Fields[] {
  check(Array.isArray(value) && value.length <= limit && value.every(record), unavailable);
  return value;
}

function cartesian(uri: string, data: Fields) {
  const { type, labels } = data;
  check(type === 'line' || type === 'bar' || type === 'scatter', unavailable);
  check(uri === 'ui://' + type + '/chart', unavailable);
  const points: Fields[] = [];
  const names = new Set<string>();
  for (const set of rows(data.datasets, 256)) {
    const series = set.label;
    check(
      typeof series === 'string' && series.length > 0 && series.length <= 160 && !names.has(series),
      unavailable
    );
    names.add(series);
    check(
      Array.isArray(set.data) && set.data.length && set.data.length + points.length <= 10_000,
      unavailable
    );
    const numeric = typeof set.data[0] === 'number';
    if (numeric)
      check(
        type !== 'scatter' && Array.isArray(labels) && labels.length === set.data.length,
        unavailable
      );
    else check(labels == null, unavailable);
    for (const [i, point] of set.data.entries()) {
      if (numeric && Array.isArray(labels)) {
        points.push({ x: i + 1, y: point, label: labels[i], series });
      } else {
        check(record(point), unavailable);
        points.push({ x: point.x, y: point.y, series });
      }
    }
  }
  return {
    component: type === 'line' ? 'LineChart' : type === 'bar' ? 'BarChart' : 'ScatterPlot',
    points,
  };
}

function probability(negLog: unknown) {
  check(typeof negLog === 'number' && negLog >= 0 && negLog <= 300, unavailable);
  return 10 ** -negLog;
}

// Only map the public plotting fields of canonical render_figure requests.
// Aliases, dashboards or unsupported encodings keep their original card.
function plot(kind: string, data: Fields, uri: string) {
  if (kind === 'chart') return cartesian(uri, data);
  if (kind === 'network' && uri === 'ui://network/graph') {
    check(data.directed == null || data.directed === false, unavailable);
    return {
      component: 'NetworkGraph',
      nodes: rows(data.nodes, 512).map(({ id, label, group, value }) => {
        check(value == null, unavailable);
        return { id, label: label ?? id, ...(group != null ? { group } : {}) };
      }),
      edges: rows(data.links, 2048).map(({ source, target, label, value }) => ({
        source,
        target,
        ...(label != null ? { label } : {}),
        ...(value != null ? { weight: value } : {}),
      })),
    };
  }
  if (kind === 'kaplan_meier' && uri === 'ui://kaplanmeier/chart') {
    return {
      component: 'KaplanMeierPlot',
      series: rows(data.groups, 256).map(({ label, points }) => ({ label, points })),
    };
  }
  check(uri === 'ui://' + kind + '/chart', unavailable);
  switch (kind) {
    case 'histogram': {
      check(
        Array.isArray(data.values) && data.values.length > 0 && data.values.length <= 10_000,
        unavailable
      );
      check(
        data.bins == null ||
          (typeof data.bins === 'number' && Number.isInteger(data.bins) && data.bins >= 0),
        unavailable
      );
      const bins = data.bins
        ? Math.min(200, data.bins)
        : Math.ceil(Math.log2(data.values.length) + 1);
      return { component: 'Histogram', values: data.values, bins };
    }
    case 'heatmap':
      return {
        component: 'Heatmap',
        rows: data.yLabels,
        columns: data.xLabels,
        values: data.values,
      };
    case 'volcano':
      return {
        component: 'VolcanoPlot',
        foldChangeThreshold: data.fcThreshold ?? 1,
        pThreshold: probability(data.pThreshold ?? 1.301),
        points: rows(data.points).map((p, i) => ({
          label: p.label ?? 'Point ' + (i + 1),
          log2FoldChange: p.log2fc,
          pValue: probability(p.negLog10P),
        })),
      };
    case 'manhattan':
      return {
        component: 'ManhattanPlot',
        threshold: probability(data.significanceLine ?? 7.301),
        points: rows(data.points).map((p, i) => ({
          label: p.label ?? 'Point ' + (i + 1),
          chromosome: p.chrom,
          position: p.pos,
          pValue: probability(p.negLog10P),
        })),
      };
    default:
      return undefined;
  }
}

// Never read the HTML sibling. The original document stays in its reviewed
// side-panel path. In chat only a fresh, locally validated catalog plot exists.
export function figurePreview(surfaces: Surface[], request: FigureRequest): Component | undefined {
  const [surface] = surfaces;
  if (surfaces.length !== 1 || request.surfaceUri !== 'ui://biorouter/a2ui/' + surface.surfaceId)
    return;
  const item = surface.components.get('root');
  const { args, artifactUri } = request;
  if (
    item?.component !== 'Figure' ||
    surface.components.size !== 1 ||
    typeof item.kind !== 'string'
  )
    return;
  try {
    new JsonBudget().inspect(args);
    if (!record(args) || args.kind !== item.kind || !record(args.data)) return;
    const data = args.data;
    const chart = plot(item.kind, data, artifactUri);
    if (!chart) return;
    const axes = (
      ['histogram', 'heatmap', 'kaplan_meier', 'chart'].includes(item.kind)
        ? [data.xAxisLabel, data.yAxisLabel]
        : []
    )
      .map((label, i) =>
        typeof label === 'string' && label ? (i === 0 ? 'X · ' : 'Y · ') + label : ''
      )
      .filter(Boolean)
      .join('   ');
    const component = { id: 'root', ...chart, ...(axes ? { caption: axes } : {}) };
    const [validated] = foldMessages([
      {
        version: VERSION,
        createSurface: {
          surfaceId: surface.surfaceId,
          catalogId: CATALOG_ID,
          components: [component],
        },
      },
    ]);
    return validated.components.get('root');
  } catch {
    return undefined;
  }
}
