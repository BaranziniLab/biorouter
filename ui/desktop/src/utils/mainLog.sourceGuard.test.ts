// @vitest-environment node
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import ts from 'typescript';
import { beforeAll, describe, expect, it } from 'vitest';

/**
 * The desktop app's own log says what the app did, never what a person wrote or a chat holds
 * (docs/security/log-files.md).
 *
 * The app used to write the whole first message of a new window and every deep link to `main.log`.
 * This reads every log call in the code the main process and the preload script load, and every
 * `logInfo(` call that a page forwards to the main log. It refuses what a `catch` was given, whatever
 * its name, and a value whose name says that it holds words, a link, a setting or an error. A count,
 * an id or a version is fine, and so is anything handed to a function of `logText.ts`.
 *
 * It reads names, not values: a message kept in a variable called `x` is not found, nor an error
 * that was given another name first. It reads syntax, not text, so a comment never counts.
 */
const SRC = join(__dirname, '..');
const ROOTS = ['main.ts', 'preload.ts'];

/** What these write is held by `logText.test.ts`. */
const SAFE_CALLS = new Set([
  'errorKind',
  'errorTrace',
  'linkForLog',
  'libraryLine',
  'withoutQuery',
]);
const COUNTS = new Set(['length', 'size', 'byteLength']);
const LOG_METHODS = /^(?:log|info|warn|error|debug|verbose|silly|trace)$/;
const LOGGERS = /(?:^|\.)(?:log|logger|console)$/;

/** The last word of a name that can hold text, a link, a setting or an error: `initialMessage`. */
const HOLDS_WORDS = new Set(
  (
    'answer args argument arguments body command cmd config content contents conversation cookie ' +
    'cookies data deeplink description detail details draft e env environment err error errors ex ' +
    'exception header headers href html info input json key keys line link links message messages ' +
    'note notification object output override params parameters passcode password payload problem ' +
    'problems prompt query reason reply response result results secret selection settings stack ' +
    'stderr stdout text title token transcript uri url urls value values why words workflow yaml'
  ).split(' ')
);

/**
 * The values with such a name that were read and hold none of it, and what each one is. A line whose
 * log call is gone fails the test, so this list says what the code does today.
 */
const REVIEWED: Readonly<Record<string, string>> = {
  'biorouterd.ts: data': 'what the daemon prints, which the rule holds where it is written',
  'biorouterd.ts: found.why': 'a sentence of this module, with versions and an error kind',
  'biorouterd.ts: line': 'what the daemon prints, which the rule holds where it is written',
  'browser/chromeImport/importer.ts: report.settings': 'the names of the settings taken over',
  'browser/chromeImport/service.ts: removedCookies': 'a count',
  'main.ts: details': 'the counts and outcomes of a Chrome import',
  'main.ts: event.reason': '`replaced` or `gone`',
  'main.ts: line': 'a line of the fn key trace, made of event kinds and times',
  'main.ts: logMessage': 'a line of a page, which this test reads where the page writes it',
  'main.ts: message': 'a sentence of dragGhostWindow, chromeImport or crewSharePath',
  'main.ts: problem': 'what the module loader said about node-pty',
  'main.ts: problems': 'what the module loader said about node-pty',
  'main.ts: reason': 'a sentence of this module',
  'utils/autoUpdater.ts: log_message': 'the progress of a download, in numbers',
  'utils/autoUpdater.ts: message': 'a sentence of macUpdateInstall, with an error kind',
  'utils/autoUpdater.ts: navigator.onLine': 'true or false',
  'utils/autoUpdater.ts: reason': 'what started the check',
  'utils/crewSharePath.ts: DEV_AUTO_CONFIRM_SHARE_ENV': "a variable's name",
  'utils/dictationAnywhere.ts: result': '`copied` or `review`',
  'utils/embeddedBrowser.ts: verdict.reason': 'the kind of address that was refused',
  'utils/extensionUpdater.ts: decision.reason': 'a sentence of extensionReleaseSource',
  'utils/mainThreadWatchdog.ts: detail': 'the load of the machine and the names of IPC channels',
};

interface Finding {
  at: string;
  value: string;
}

const lastWord = (name: string): string =>
  name
    .split(/(?=[A-Z][a-z])|_|(?<=[a-z])(?=[A-Z])/)
    .slice(-1)[0]
    .toLowerCase();

function parse(file: string, text: string): ts.SourceFile {
  return ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
}

/** Whether a call writes to the log or prints: `log.info`, `log[level]`, `deps.log`, `logInfo`. */
function isLogCall(call: ts.CallExpression): boolean {
  const callee = call.expression;
  if (ts.isIdentifier(callee)) return callee.text === 'log' || callee.text === 'logInfo';
  if (ts.isElementAccessExpression(callee)) return LOGGERS.test(callee.expression.getText());
  if (!ts.isPropertyAccessExpression(callee)) return false;
  const method = callee.name.text;
  if (method === 'logInfo') return true;
  const owner = callee.expression.getText();
  if (method === 'log') return owner !== 'Math';
  if (method === 'write') return /^process\.std(?:out|err)$/.test(owner);
  return LOG_METHODS.test(method) && LOGGERS.test(owner);
}

/** Whether a function is what `.catch(..)` or the second place of `.then(..)` calls with an error. */
function isGivenTheError(callback: ts.Node): boolean {
  const call = callback.parent;
  if (!ts.isCallExpression(call) || !ts.isPropertyAccessExpression(call.expression)) return false;
  const place = { catch: 0, then: 1 }[call.expression.name.text];
  return place !== undefined && call.arguments[place] === callback;
}

/** Whether a name is what a `catch` around it was given: `failure` in `.catch((failure) => ..)`. */
function isCaught(name: ts.Identifier): boolean {
  const isIt = (declared?: ts.Node) => declared?.getText() === name.text;
  for (let scope: ts.Node = name.parent; scope; scope = scope.parent) {
    if (ts.isCatchClause(scope) && isIt(scope.variableDeclaration?.name)) return true;
    if (ts.isFunctionLike(scope) && scope.parameters.some((given) => isIt(given.name))) {
      return isGivenTheError(scope);
    }
  }
  return false;
}

/** The values in `node` that could reach the log line as words. */
function wordy(node: ts.Node): ts.Node[] {
  if (ts.isIdentifier(node) && node.text === 'JSON') return [];
  if (ts.isIdentifier(node)) {
    return HOLDS_WORDS.has(lastWord(node.text)) || isCaught(node) ? [node] : [];
  }
  if (ts.isPropertyAccessExpression(node)) {
    if (COUNTS.has(node.name.text)) return [];
    // `error.code` is a code whatever holds it; `data.title` is a title.
    return HOLDS_WORDS.has(lastWord(node.name.text)) ? [node] : [];
  }
  if (ts.isCallExpression(node)) {
    const callee = node.expression;
    if (ts.isIdentifier(callee) && SAFE_CALLS.has(callee.text)) return [];
    // `text.slice(0, 10)` is still the text.
    const owner = ts.isPropertyAccessExpression(callee) ? wordy(callee.expression) : [];
    return [...owner, ...node.arguments.flatMap(wordy)];
  }
  if (ts.isConditionalExpression(node)) return [...wordy(node.whenTrue), ...wordy(node.whenFalse)];
  if (ts.isTypeOfExpression(node) || ts.isPrefixUnaryExpression(node)) return [];
  if (ts.isBinaryExpression(node)) {
    const operator = node.operatorToken.kind;
    const compares =
      operator >= ts.SyntaxKind.FirstBinaryOperator &&
      [
        ts.SyntaxKind.EqualsEqualsEqualsToken,
        ts.SyntaxKind.ExclamationEqualsEqualsToken,
        ts.SyntaxKind.LessThanToken,
        ts.SyntaxKind.GreaterThanToken,
        ts.SyntaxKind.InstanceOfKeyword,
      ].includes(operator);
    if (compares) return [];
    if (operator === ts.SyntaxKind.AmpersandAmpersandToken) return wordy(node.right);
    return [...wordy(node.left), ...wordy(node.right)];
  }
  if (ts.isPropertyAssignment(node)) return wordy(node.initializer);
  if (ts.isShorthandPropertyAssignment(node)) return wordy(node.name);
  if (ts.isParameter(node) || ts.isTypeNode(node)) return [];
  const found: ts.Node[] = [];
  ts.forEachChild(node, (child) => void found.push(...wordy(child)));
  return found;
}

/** Every log call in a file, with the values in it that could hold words. */
function readCalls(
  file: string,
  text: string,
  only: (call: ts.CallExpression) => boolean = isLogCall
): { calls: number; findings: Finding[] } {
  const source = parse(file, text);
  const findings: Finding[] = [];
  let calls = 0;
  const visit = (node: ts.Node) => {
    if (ts.isCallExpression(node) && only(node)) {
      calls += 1;
      const line = source.getLineAndCharacterOfPosition(node.getStart()).line + 1;
      for (const value of node.arguments.flatMap(wordy)) {
        findings.push({ at: `${file}:${line}`, value: value.getText() });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return { calls, findings };
}

const forwardsToMain = (call: ts.CallExpression): boolean =>
  isLogCall(call) && /\blogInfo$/.test(call.expression.getText());

const inSrc = (path: string): string => relative(SRC, path).split(sep).join('/');

function resolveImport(from: string, specifier: string): string | undefined {
  if (!specifier.startsWith('.')) return undefined;
  const base = resolve(dirname(from), specifier);
  return [base, `${base}.ts`, `${base}.tsx`, join(base, 'index.ts')].find(
    (path) => /\.tsx?$/.test(path) && existsSync(path) && statSync(path).isFile()
  );
}

/** The files that `main.ts` and `preload.ts` load, themselves included. */
function loadedByMain(): Map<string, string> {
  const files = new Map<string, string>();
  const walk = (path: string) => {
    if (files.has(path) || path.endsWith('.gen.ts')) return;
    const text = readFileSync(path, 'utf8');
    files.set(path, text);
    const visit = (node: ts.Node) => {
      let specifier: ts.Expression | undefined;
      if (ts.isImportDeclaration(node) && !node.importClause?.isTypeOnly) {
        specifier = node.moduleSpecifier;
      } else if (ts.isExportDeclaration(node) && !node.isTypeOnly) {
        specifier = node.moduleSpecifier;
      } else if (
        ts.isCallExpression(node) &&
        node.expression.kind === ts.SyntaxKind.ImportKeyword
      ) {
        specifier = node.arguments[0];
      }
      if (specifier && ts.isStringLiteral(specifier)) {
        const next = resolveImport(path, specifier.text);
        if (next) walk(next);
      }
      ts.forEachChild(node, visit);
    };
    visit(parse(path, text));
  };
  for (const root of ROOTS) walk(join(SRC, root));
  return files;
}

function rendererFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rendererFiles(path);
    return /\.tsx?$/.test(entry.name) && !/\.(test|spec|fixture|gen|d)\.tsx?$/.test(entry.name)
      ? [path]
      : [];
  });
}

describe('what the desktop app writes to its own log', () => {
  let main: Map<string, string>;
  const reviewed = new Set<string>();
  let calls = 0;
  let findings: Finding[] = [];

  beforeAll(() => {
    main = loadedByMain();
    const take = (read: { calls: number; findings: Finding[] }) => {
      calls += read.calls;
      findings.push(...read.findings);
    };
    for (const [path, text] of main) take(readCalls(inSrc(path), text));
    for (const path of rendererFiles(SRC)) {
      if (main.has(path)) continue;
      const text = readFileSync(path, 'utf8');
      if (text.includes('logInfo')) take(readCalls(inSrc(path), text, forwardsToMain));
    }
    findings = findings.filter(({ at, value }) => {
      const entry = `${at.replace(/:\d+$/, '')}: ${value}`;
      if (!(entry in REVIEWED)) return true;
      reviewed.add(entry);
      return false;
    });
  }, 60_000);

  it('reads the files that write to it', () => {
    expect([...main.keys()].map(inSrc)).toEqual(
      expect.arrayContaining([
        'main.ts',
        'preload.ts',
        'biorouterd.ts',
        'utils/autoUpdater.ts',
        'utils/extensionUpdater.ts',
        'utils/embeddedBrowser.ts',
        'browser/agent/driver.ts',
      ])
    );
    expect(calls).toBeGreaterThan(250);
  });

  it('writes no text, link, setting or caught error', () => {
    expect(findings).toEqual([]);
  });

  it('keeps no reviewed value whose log call is gone', () => {
    expect(Object.keys(REVIEWED).filter((entry) => !reviewed.has(entry))).toEqual([]);
  });

  it.each([
    ["log.info('Sending pending initial message to window:', initialMessage);", 'initialMessage'],
    ["log.info('Processing pending deep link:', pendingDeepLink);", 'pendingDeepLink'],
    ["log.info('Stored pending deep link:', url);", 'url'],
    ['log.info(`Sending ${initialMessage.slice(0, 40)}`);', 'initialMessage'],
    ["log.info('Sending ' + pendingInitialMessages.get(id)!);", 'pendingInitialMessages'],
    ["log.info('Opening', parsedUrl.toString());", 'parsedUrl'],
    ["log.error('Failed:', error);", 'error'],
    ["log.warn('Failed:', (err as Error).message);", '(err as Error).message'],
    ["log.warn('Failed:', { stack: error.stack });", 'error.stack'],
    ['log[level](`stderr: ${line}`);', 'line'],
    ["console.log('Raw stdout from ps|grep command:', output);", 'output'],
    ['deps.log(`Update failed: ${message}`);', 'message'],
    ['window.electron?.logInfo?.(`Opening ${link}`);', 'link'],
    ['process.stdout.write(initialMessage);', 'initialMessage'],
    ["start().catch((failure) => log.error('Failed:', failure));", 'failure'],
    ['start().then(go, (failure) => log.warn(`Failed: ${failure}`));', 'failure'],
    ["try { go(); } catch (thrown) { log.warn('Failed:', String(thrown)); }", 'thrown'],
  ])('refuses %s', (call, value) => {
    expect(readCalls('old.ts', call)).toEqual({ calls: 1, findings: [{ at: 'old.ts:1', value }] });
  });

  it.each([
    'log.info(`Sending the first message to window ${windowId} (${initialMessage.length} characters)`);',
    "log.info('Processing pending deep link:', linkForLog(pendingDeepLink));",
    "log.error('Failed:', errorKind(error));",
    'log.warn(`Not accessible (${error.code}): ${workingDir}`);',
    "start().catch((failure) => log.error('Failed:', errorKind(failure), failure.code));",
    "try { go(); } catch (at) { ids.forEach((at) => log.info('Tried', at)); }",
    "log.info('Update available:', info.version);",
    "// log.info('A comment is not a call:', initialMessage);\nlog.info('React ready');",
  ])('accepts %s', (call) => {
    expect(readCalls('new.ts', call)).toEqual({ calls: 1, findings: [] });
  });
});
