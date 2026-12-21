// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import catalog from '../../../../crates/biorouter-mcp/src/a2ui/catalog.json';
import {
  A2UIError,
  foldMessages,
  parseMessages,
  resolveComponent,
  resolveComponents,
  setModelValue,
} from './engine';
import { CATALOG_ID, MIME, VERSION } from './protocol';
import { selectToolSurface } from './toolResource';

const version = VERSION;
const surfaceId = 'sample';
const root = { id: 'root', component: 'Text', text: 'Example' };
const path = (key: string) => ({ '@path': key });
const create = (extra: Record<string, unknown> = {}) => ({
  version,
  createSurface: { surfaceId, catalogId: CATALOG_ID, ...extra },
});
const update = (...components: unknown[]) => ({
  version,
  updateComponents: { surfaceId, components },
});
const set = (key: string, value: unknown) => ({
  version,
  updateDataModel: { surfaceId, path: key, value },
});
const remove = { version, deleteSurface: { surfaceId } };
const view = (component: Record<string, unknown>, dataModel = {}) =>
  foldMessages([create({ components: [{ id: 'root', ...component }], dataModel })])[0];

describe('A2UI 1.0 wire format and catalog', () => {
  it('accepts the same complete catalog example as the Rust projector', () => {
    const source = readFileSync(
      new URL(
        '../../../../crates/biorouter-mcp/tests/fixtures/a2ui/all-components.json',
        import.meta.url
      ),
      'utf8'
    );
    const groups: unknown[] = JSON.parse(source);
    const surfaces = groups.flatMap((group) => foldMessages(parseMessages(JSON.stringify(group))));
    const types = surfaces.flatMap((s) =>
      Array.from(resolveComponents(s).values(), (c) => c.component)
    );
    expect(new Set(types)).toEqual(new Set(Object.keys(catalog.components)));
    expect(resolveComponent(surfaces[0], 'review').action).toEqual({
      event: {
        name: 'compare',
        context: { mode: 'mean', showLabels: true, notes: 'Include the range' },
      },
    });
  });

  it('pairs generated figures with only their local chart addresses', () => {
    const component = { component: 'Figure', kind: 'custom', summary: 'Two linked charts.' };
    expect(resolveComponent(view(component), 'root')).toMatchObject(component);
    const resource = (value: object) => ({ type: 'resource' as const, resource: value as never });
    const page = (uri: string) => resource({ uri, mimeType: 'text/html', blob: '' });
    const surface = resource({
      uri: 'ui://biorouter/a2ui/00000000-0000-4000-8000-000000000000',
      mimeType: MIME,
      text: '[]',
    });
    const figure = (uri: string) =>
      selectToolSurface('a2ui__render_figure', [surface, page(uri)])?.figure;
    expect(figure('ui://custom/view')).toEqual(page('ui://custom/view'));
    expect(figure('ui://custom/other')).toBeUndefined();
    const chart = 'ui://vega-lite/fig-a1b2c3';
    expect(figure(chart)).toEqual(page(chart));
    expect(figure('ui://vega-lite/series1')).toEqual(page('ui://vega-lite/series1'));
    for (const id of ['', '-x', 'x-', 'x--y', 'A', 'x/y', '../x', 'x?q', 'x#y', 'a'.repeat(41)]) {
      expect(figure('ui://vega-lite/' + id)).toBeUndefined();
    }
    expect(
      selectToolSurface('a2ui__render_dashboard', [surface, page(chart)])?.figure
    ).toBeUndefined();
    expect(selectToolSurface('other__render_figure', [surface, page(chart)])).toBeNull();
    expect(
      selectToolSurface('a2ui__render_figure', [surface, page(chart), page(chart)])?.figure
    ).toBeUndefined();
  });

  it('supports inline, JSON Lines, and messages split within one list', () => {
    const start = create({ sendDataModel: false });
    const add = update({ ...root, text: path('/heading') });
    const final = set('/heading', 'Readings');
    expect(parseMessages(JSON.stringify(add))).toEqual([add]);
    const lines = [start, add, final].map((m) => JSON.stringify(m)).join('\r\n  \r\n');
    const [surface] = foldMessages(parseMessages(lines));
    expect(resolveComponent(surface, 'root')).toEqual({ ...root, text: 'Readings' });
    expect(surface.components.get('root')?.text).toEqual(path('/heading'));
    expect(foldMessages([start, add, final, update(root), remove])).toEqual([]);
    expect(foldMessages([start, remove, create({ components: [root] })])).toHaveLength(1);
  });

  it('keeps the same ids independent across folds and surfaces', () => {
    const first = view({ ...root, text: path('/reading') }, { reading: 'A' });
    const second = view({ ...root, text: path('/reading') }, { reading: 'B' });
    expect(resolveComponent(first, 'root').text).toBe('A');
    expect(resolveComponent(second, 'root').text).toBe('B');
    expect(() => foldMessages([update(root)])).toThrow(A2UIError);
    expect(() =>
      foldMessages([
        create({ dataModel: { reading: 'A' }, components: [root] }),
        create({ surfaceId: 'other', components: [{ ...root, text: path('/reading') }] }),
      ])
    ).toThrow(A2UIError);
  });

  it('keeps bad input out of diagnostics', () => {
    for (const source of [
      '',
      '[]',
      'true',
      '[[{}]]',
      '{"do-not-echo":',
      '{"version":"do-not-echo"}',
    ]) {
      const read = () => foldMessages(parseMessages(source));
      expect(read).toThrow(A2UIError);
      expect(read).not.toThrow(/do-not-echo/);
    }
  });

  it('rejects unsupported operations and mismatched, extra or missing fields', () => {
    const start = create({ components: [root] });
    const sequences = [
      [{ ...start, version: 'v0.9' }],
      [{ ...start, extra: true }],
      [{ ...start, deleteSurface: { surfaceId } }],
      [create({ catalogId: 'other', components: [root] })],
      [create({ sendDataModel: true, components: [root] })],
      [create({ metadata: {}, components: [root] })],
      [create({ components: [] })],
      [start, start],
      [remove],
      [set('/', {})],
      [start, remove, remove],
      [start, update()],
      [start, { version, updateDataModel: { surfaceId } }],
      [start, { version, callRendererFunction: { surfaceId } }],
      [start, { version, action: { surfaceId } }],
      [start, { version, agentFunctionResponse: { surfaceId } }],
    ];
    for (const sequence of sequences) expect(() => foldMessages(sequence)).toThrow(A2UIError);
  });

  it('rejects hidden structure, remote content, unsupported catalog types and executable fields', () => {
    const invalid = [
      { ...root, component: 'toString' },
      { component: 'Surface', child: 'root' },
      { ...root, style: {} },
      { ...root, '@catalogId': 'remote' },
      { ...root, props: { text: 'extra' } },
      { ...root, text: { '@call': 'foreign' } },
      { ...root, text: { '@path': '/label', fallback: 'x' } },
      { component: 'Text', text: '<img src="outside">' },
      { component: 'Text', text: 'trick\u202e' },
      { component: 'Text', text: 'a\u001bb' },
      { component: 'ArtifactViewer', name: 'example', url: 'https://example.invalid' },
      { component: 'Figure', summary: 'summary', kind: 'chart', html: 'content' },
      { component: 'Figure', summary: 'summary', kind: 'unknown' },
      { component: 'WebView', src: 'about:blank' },
      {
        component: 'Decision',
        question: 'Example',
        choices: [{ label: 'A', value: 'a' }],
        approvalId: 'test',
      },
    ];
    for (const item of invalid) expect(() => view(item)).toThrow(A2UIError);
  });
});

describe('A2UI model and bindings', () => {
  it('updates escaped keys and existing array indexes immutably, deleting nulls', () => {
    const dataModel = { 'a/b': { 'x~y': ['one', 'two'] }, stale: 1 };
    const [surface] = foldMessages([
      create({ components: [{ ...root, text: path('/a~1b/x~0y/0') }], dataModel }),
      set('/a~1b/x~0y/1', 'updated'),
      set('/a~1b/x~0y/0', null),
      set('/stale', null),
      set('/missing/leaf', false),
    ]);
    expect(surface.dataModel).toEqual({ 'a/b': { 'x~y': ['updated'] }, missing: { leaf: false } });
    expect(resolveComponent(surface, 'root').text).toBe('updated');
    expect(dataModel['a/b']['x~y']).toEqual(['one', 'two']);
    expect(setModelValue(surface.dataModel, '/', null)).toEqual({});
    expect(setModelValue(surface.dataModel, '', { fresh: true })).toEqual({ fresh: true });
  });

  it('resolves typed bindings before rendering and rechecks local edits', () => {
    const surface = view(
      { component: 'CheckBox', label: path('/name'), value: path('/checked') },
      { name: 'Show grid', checked: false }
    );
    const draft = { ...surface, dataModel: setModelValue(surface.dataModel, '/checked', true) };
    expect(resolveComponents(draft).get('root')?.value).toBe(true);
    expect(resolveComponent(surface, 'root').value).toBe(false);
    expect(() =>
      resolveComponent({ ...surface, dataModel: { name: 'Show grid', checked: 'yes' } }, 'root')
    ).toThrow(A2UIError);
    expect(() => view({ ...root, text: path('/missing') })).toThrow(A2UIError);
    expect(() =>
      view({ component: 'LineChart', points: path('/rows') }, { rows: [{ x: 0, y: 'bad' }] })
    ).toThrow(A2UIError);
    expect(() => view({ component: 'Card', child: path('/key') }, { key: 'root' })).toThrow(
      A2UIError
    );
  });

  it('rejects prototype access, malformed escapes, implicit array growth and chained bindings', () => {
    const start = create({ components: [root], dataModel: { list: [1], nested: 3 } });
    for (const key of [
      'no-slash',
      '/~',
      '/~2',
      '/list/-',
      '/list/01',
      '/list/1',
      '/nested/child',
      '/constructor/name',
      '/prototype/value',
      '/__proto__/value',
      '/@call',
      '/a'.repeat(33),
    ]) {
      expect(() => foldMessages([start, set(key, 'x')])).toThrow(A2UIError);
    }
    for (const unsafe of [
      path('/list'),
      { '@call': 'function' },
      JSON.parse('{"__proto__":1}'),
      { constructor: 1 },
    ]) {
      expect(() => foldMessages([start, set('/value', unsafe), set('/value', null)])).toThrow(
        A2UIError
      );
    }
    expect(() => foldMessages([start, set('/a'.repeat(32), { deep: 1 })])).toThrow(A2UIError);
    expect(() => foldMessages([start, set('/', [])])).toThrow(A2UIError);
  });

  it('requires a text child and a simple event with visible scalar context', () => {
    const label = { ...root, id: 'label' };
    const button = { id: 'root', component: 'Button', child: 'label' };
    const valid = { event: { name: 'compare', context: { visible: path('/value') } } };
    const start = create({ dataModel: { value: 4 } });
    for (const action of [
      { event: { name: 'compare', context: { 'bad key': true } } },
      { event: { name: 'compare', context: { hidden: { extra: 'details' } } } },
      { event: { name: 'compare', grantPermission: true } },
      { functionCall: {} },
    ])
      expect(() => foldMessages([start, update({ ...button, action }, label)])).toThrow(A2UIError);
    expect(() =>
      foldMessages([
        start,
        update({ ...button, action: valid }, { id: 'label', component: 'Divider' }),
      ])
    ).toThrow(A2UIError);
    const [surface] = foldMessages([start, update({ ...button, action: valid }, label)]);
    expect(resolveComponent(surface, 'root').action).toEqual({
      event: { name: 'compare', context: { visible: 4 } },
    });
  });
});

describe('A2UI bounds and data integrity', () => {
  it('requires a tree with no cycles, aliases, duplicate ids, or disconnected components', () => {
    const leaf = { ...root, id: 'leaf' };
    const card = { component: 'Card', id: 'root', child: 'leaf' };
    for (const list of [
      [root, root],
      [root, leaf],
      [leaf],
      [card],
      [{ ...card, child: 'root' }],
      [{ id: 'root', component: 'Row', children: ['leaf', 'leaf'] }, leaf],
    ]) {
      expect(() => foldMessages([create(), update(...list)])).toThrow(A2UIError);
    }
    const chain = Array.from({ length: 32 }, (_, i) => ({
      id: i ? 'c' + i : 'root',
      component: 'Card',
      child: 'c' + (i + 1),
    }));
    expect(() => foldMessages([create(), update(...chain, { ...leaf, id: 'c32' })])).toThrow(
      A2UIError
    );
  });

  it('limits source bytes, aggregate binding expansion, message counts, components and surfaces', () => {
    expect(() => parseMessages(JSON.stringify({ label: 'é'.repeat(524288) }))).toThrow(A2UIError);
    expect(() => parseMessages(JSON.stringify(Array(257).fill({})))).toThrow(A2UIError);
    const count = Array.from({ length: 33 }, (_, i) =>
      create({ surfaceId: 's' + i, components: [root] })
    );
    expect(() => foldMessages(count)).toThrow(A2UIError);
    const children = Array.from({ length: 256 }, (_, i) => 'c' + i);
    const list = children.map((id) => ({ ...root, id }));
    expect(() =>
      foldMessages([create(), update({ id: 'root', component: 'Row', children }), update(...list)])
    ).toThrow(A2UIError);
    const large = { ...root, text: path('/block') };
    const inputs = ['a', 'b'].map((id) =>
      create({ surfaceId: id, components: [large], dataModel: { block: 'small' } })
    );
    const expanded = Array.from({ length: 8 }, (_, i) => ({ ...large, id: 'c' + i }));
    expect(() =>
      foldMessages([
        create({ dataModel: { block: 'a'.repeat(140000) } }),
        update(
          { id: 'root', component: 'Column', children: expanded.map((item) => item.id) },
          ...expanded
        ),
      ])
    ).toThrow(A2UIError);
    expect(foldMessages(inputs)).toHaveLength(2);
  });

  it('enforces cross-field and numeric constraints on synthetic data', () => {
    const node = { id: 'n', label: 'North' };
    const field = { type: 'number', name: 'n', label: 'Count', min: 0, max: 1 };
    const invalid = [
      { component: 'Heatmap', columns: ['A'], rows: ['X'], values: [[0, 1]] },
      { component: 'DataFrameViewer', columns: ['A'], rows: [[0, 1]] },
      { component: 'NetworkGraph', nodes: [node, node], edges: [] },
      { component: 'PipelineGraph', nodes: [node], edges: [{ source: 'n', target: 'absent' }] },
      { component: 'Histogram', values: [1], bins: 2.5 },
      { component: 'Histogram', values: Array(10001).fill(1) },
      { component: 'LineChart', points: [{ x: 1, y: Infinity }] },
      { component: 'VolcanoPlot', points: [{ label: 'A', log2FoldChange: 1, pValue: 1.2 }] },
      {
        component: 'KaplanMeierPlot',
        series: [
          {
            label: 'A',
            points: [
              { time: 2, survival: 1 },
              { time: 1, survival: 1 },
            ],
          },
        ],
      },
      { component: 'TextField', label: 'Your API key' },
      { component: 'ParameterForm', fields: [{ ...field, value: 2 }] },
      { component: 'ParameterForm', fields: [field, field] },
      { component: 'ParameterForm', fields: [{ name: 'secretKey', type: 'text', label: 'Notes' }] },
      {
        component: 'ChoicePicker',
        label: 'Pick',
        options: [{ label: 'A', value: 'a' }],
        value: 'b',
      },
      {
        component: 'Decision',
        question: 'Next?',
        choices: [
          { label: 'A', value: 'a' },
          { label: 'B', value: 'a' },
        ],
      },
    ];
    for (const item of invalid) expect(() => view(item)).toThrow(A2UIError);
  });
});
