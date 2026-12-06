/**
 * The generated API client, as a browser test stubs it.
 *
 * A `*.browser.test.tsx` bundles real components with esbuild and replaces `src/api` with a
 * module written by hand, naming only the routes the page under test calls. esbuild refuses a
 * bundle in which any module imports a name that stub does not export, so a new import of the
 * client anywhere in the bundled graph broke tests that never call it (`codingAgentCatalog` in
 * `settings/models/modelInterface.ts`, 2026-12-06).
 *
 * `withEveryApiExport` keeps the hand-written answers and adds every other runtime export of the
 * generated client, read from `src/api/index.ts` itself, as a function that rejects and names
 * itself. A page that really calls one fails loudly instead of reading an invented answer.
 */
import { buildSync, type BuildOptions } from 'esbuild';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const API_INDEX = resolve(dirname(fileURLToPath(import.meta.url)), '../api/index.ts');

/** The runtime names a module exports, as esbuild reads them (type exports are erased). */
function exportedNames(input: Pick<BuildOptions, 'entryPoints' | 'stdin'>): string[] {
  const result = buildSync({
    ...input,
    bundle: false,
    write: false,
    format: 'esm',
    metafile: true,
    outfile: 'exports.js',
    logLevel: 'silent',
  });
  return Object.values(result.metafile.outputs).flatMap((output) => output.exports);
}

/**
 * `stub` (JavaScript) plus a rejecting export for every client export it does not define. The
 * additions are exported under aliases, so a local the stub keeps (its `status` fixture, say)
 * never collides with a route of the same name.
 */
export function withEveryApiExport(stub: string): string {
  const own = new Set(exportedNames({ stdin: { contents: stub, loader: 'js' } }));
  const missing = exportedNames({ entryPoints: [API_INDEX] }).filter((name) => !own.has(name));
  if (missing.length === 0) return stub;
  const local = (index: number) => `__apiStubNotStubbed${index}`;
  return `${stub}
const __apiStubNotStubbed = (name) => async () => {
  throw new Error(name + ' is not stubbed in this browser test: add it to the test\\'s api stub');
};
${missing.map((name, index) => `const ${local(index)} = __apiStubNotStubbed(${JSON.stringify(name)});`).join('\n')}
export { ${missing.map((name, index) => `${local(index)} as ${name}`).join(', ')} };
`;
}
