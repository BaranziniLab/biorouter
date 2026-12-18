// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { A2UIError, MAX_BYTES } from './data';
import { foldMessages, resolveComponent } from './engine';
import { compileExpress } from './express';

type Example = { name: string; source: string };
const examples: {
  valid: (Example & { messages: unknown[] })[];
  invalid: Example[];
  invalidProtocol: Example[];
} = JSON.parse(
  readFileSync(
    new URL('../../../../crates/biorouter-mcp/tests/fixtures/a2ui/express.json', import.meta.url),
    'utf8'
  )
);

describe('A2UI Express and the Rust compiler share the same wire fixtures', () => {
  it.each(examples.valid)('compiles $name', ({ source, messages }) => {
    const actual = compileExpress(source);
    expect(actual).toEqual(messages);
    expect(() => foldMessages(actual)).not.toThrow();
  });

  it.each(examples.invalid)('rejects $name before rendering', ({ source }) => {
    expect(() => compileExpress(source)).toThrow(A2UIError);
  });

  it.each(examples.invalidProtocol)('refuses $name at the protocol boundary', ({ source }) => {
    expect(() => foldMessages(compileExpress(source))).toThrow(A2UIError);
  });
});

describe('A2UI Express local compilation', () => {
  it('maps mixed arguments and forward aliases without executing text', () => {
    const [surface] = foldMessages(
      compileExpress(
        [
          'root = Button(action=Event(name="review", {index: +1e1}), τίτλος)',
          'τίτλος = Text(id="saved-label", "Review")',
        ].join('\r\n')
      )
    );
    expect(resolveComponent(surface, 'root')).toEqual({
      component: 'Button',
      id: 'root',
      child: 'saved-label',
      action: { event: { name: 'review', context: { index: 10 } } },
    });
  });

  // Arguments without a name follow the catalog's order, so a new field goes last.
  it('reads axis titles by name and leaves the order of the other fields alone', () => {
    const [surface] = foldMessages(
      compileExpress(
        'root = Histogram("Age", "Pilot cohort", [41, 52, 58], xTitle="Age (years)", yTitle="People")'
      )
    );
    expect(resolveComponent(surface, 'root')).toEqual({
      component: 'Histogram',
      id: 'root',
      title: 'Age',
      caption: 'Pilot cohort',
      values: [41, 52, 58],
      xTitle: 'Age (years)',
      yTitle: 'People',
    });
  });

  it('keeps a numeric map key, escaped pointer segments and literal nulls', () => {
    const [surface] = foldMessages(
      compileExpress(
        [
          '$ = {m:{}, others:[null]}',
          '$/m/0 = "Zero"',
          '$/a~1b/~0 = "Ready"',
          'root = Column([Text($/a~1b/~0),Text($/m/0)])',
        ].join('\n')
      )
    );
    expect(surface.dataModel).toEqual({
      m: { '0': 'Zero' },
      others: [null],
      'a/b': { '~': 'Ready' },
    });
    expect(resolveComponent(surface, 'root_children_0').text).toBe('Ready');
    expect(resolveComponent(surface, 'root_children_1').text).toBe('Zero');
  });

  it.each([
    'root=Text("first") next=Divider()',
    'root=Text("bad\\q")',
    'root=Text("ok",id="alias")',
    'root=Card(Text("hi",id="root"))',
    'root=Text("hi",catalogId="foreign")',
    'root=Text(_)',
    'root=Text(text=_)',
    'root=Button(Text("Sample"),Event("ask",context={"@call":"forbidden"}))',
    'root=Button(Text("Sample"),openUrl("forbidden"))',
    'root=Text($relative)',
    'root=Text($/x~2y)',
    'root=Histogram(values=[9007199254740992])',
    '$/items/10001="x"\nroot=Text("sample")',
    '$/a/9999="x"\nroot=Text("sample")\nsurface("other")\n$/b/1="y"\nroot=Text("sample")',
    '$/x=1\n$/x/y=2\nroot=Text("sample")',
    '$/x/y="<script>"\n$/x={}\nroot=Text("sample")',
    'surface("empty")',
    'surface("empty")\nsurface("again")\nroot=Text("sample")',
    'constructor=Text("A",id="x")\nroot=Card("x")',
    '$/prototype/path="x"\nroot=Text("sample")',
    '$/x={a:1,a:2}\nroot=Text("sample")',
    '$/x=$/y\nroot=Text("sample")',
    '$/x={a: false}\nroot=Text($/x/__proto__)',
  ])('rejects malformed or unsupported input %#', (source) => {
    expect(() => compileExpress(source)).toThrow(A2UIError);
  });

  it('caps the source, compiled representation, containers and statements', () => {
    const invalid = [
      'root=Text("' + 'é'.repeat(MAX_BYTES / 2) + '")',
      'root=Text("' + 'x'.repeat(MAX_BYTES - 32) + '")',
      '$/v=' + '['.repeat(4000) + '0' + ']'.repeat(4000),
      '$/v=[' + '0,'.repeat(10002) + ']',
      Array.from({ length: 257 }, (_, n) => 'key' + n + '=Divider()').join('\n'),
      Array.from({ length: 257 }, (_, n) => '$/item' + n + '=0').join('\n'),
      'deleteSurface("x")\n'.repeat(257),
    ];
    for (const source of invalid) expect(() => compileExpress(source)).toThrow(A2UIError);
  });

  it('never reflects supplied text in diagnostics or retains an earlier block', () => {
    const marker = 'synthetic-marker';
    expect(() => compileExpress('root=Text("' + marker + '")\nunknown(')).toThrow(A2UIError);
    try {
      compileExpress('root=Text("' + marker);
      expect.fail('Incomplete strings cannot compile');
    } catch (error) {
      expect(error).toBeInstanceOf(A2UIError);
      expect(String(error)).not.toContain(marker);
    }
    expect(() => foldMessages(compileExpress('root=Text($/unknown)'))).toThrow(A2UIError);
  });
});
