import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';
import { THEME_FAMILY_IDS } from '../styles/themes.generated';
import { isThemeFamilyId, resolveAppearance, type SavedAppearance } from './themeAppearance';
import { isWindowCanvasMode, windowCanvas, type WindowCanvasMode } from './windowCanvas';

/**
 * A chat window must never show a colour the app does not paint.
 *
 * The native window background is what the screen shows wherever the renderer's
 * last frame does not reach — for a few frames of every live resize, and for as
 * long as a loaded GPU process is late. It was the `vibrancy: 'window'` material
 * over Electron's default `#FFF`, so a dark app showed a white band on every
 * resize under load (measured: docs/desktop-ui/window-scaling-regressions.md,
 * "Unpainted window area").
 *
 * ⚠ **None of this is visible to jsdom**, and no component test can see it: there
 * is no window, no compositor and no late frame here. So the facts are read from
 * the shipped source — `main.ts` cannot be imported at all (it imports Electron
 * at the top), and the canvas colour lives in `main.css`. The renderer half (the
 * report on mount, on click, on an OS flip) is behavioural, in
 * contexts/ThemeContext.windowCanvas.test.tsx.
 */

describe('native canvas before the first renderer report', () => {
  const initialCanvas = (saved: SavedAppearance | undefined, dark: boolean) =>
    windowCanvas(resolveAppearance(null, saved, dark)).toLowerCase();

  it('uses the last explicit mode and family even when the OS disagrees', () => {
    const themeFamily = 'alma-mater';
    expect(initialCanvas({ themeFamily, windowCanvasMode: 'dark' }, false)).toBe('#0a1327');
    expect(initialCanvas({ themeFamily, windowCanvasMode: 'light' }, true)).toBe('#f2f3f4');
  });

  it('uses the current OS mode with the saved family when following the system', () => {
    const saved = { themeFamily: 'alma-mater', themeFollowsSystem: true };
    expect(initialCanvas({ ...saved, windowCanvasMode: 'dark' }, false)).toBe('#f2f3f4');
    expect(initialCanvas({ ...saved, windowCanvasMode: 'light' }, true)).toBe('#0a1327');
  });

  it('follows the OS on a first launch, like the page does', () => {
    expect(initialCanvas(undefined, true)).toBe('#131312');
    expect(initialCanvas(undefined, false)).toBe('#ffffff');
  });

  it.each([null, '', 'system', 'DARK', '#131312', 1, {}])(
    'rejects a malformed saved mode %j and unknown family',
    (windowCanvasMode) => {
      const saved = { themeFamily: 'constructor', windowCanvasMode } as SavedAppearance;
      expect(initialCanvas(saved, true)).toBe('#131312');
      expect(initialCanvas(saved, false)).toBe('#ffffff');
    }
  );
});

describe('isWindowCanvasMode', () => {
  it('accepts exactly the two modes — the IPC payload is never a colour', () => {
    expect(isWindowCanvasMode('light')).toBe(true);
    expect(isWindowCanvasMode('dark')).toBe(true);
    for (const v of ['system', '#000000', 'rgba(0,0,0,0)', '', null, undefined, 0, ['dark']]) {
      expect(isWindowCanvasMode(v), JSON.stringify(v)).toBe(false);
    }
  });
});

describe('native window backgrounds match main.css', () => {
  const css = readFileSync(join(__dirname, '../styles/main.css'), 'utf8').replace(
    /\/\*[\s\S]*?\*\//g,
    ''
  );

  /** Every top-level `selector { … }` block with its custom-property declarations. */
  const blocks = [...css.matchAll(/(^|\n)([^{}\n][^{}]*?)\{([^{}]*)\}/g)].map((m) => ({
    // The selector is the last line before the brace; lines above it are the
    // at-rule statements (`@import`, `@custom-variant`) the pattern swept up.
    selector: m[2].trim().split('\n').pop()!.trim(),
    decls: Object.fromEntries(
      [...m[3].matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map((d) => [d[1], d[2].trim()])
    ),
  }));
  // What an unqualified `var()` falls back to: Tailwind's `@theme` scale (emitted
  // on :root) and the hand-authored bare `:root` block.
  const globals: Record<string, string> = Object.assign(
    {},
    ...blocks.filter((b) => b.selector === '@theme' || b.selector === ':root').map((b) => b.decls)
  );

  const resolve = (value: string, own: Record<string, string>, depth = 0): string => {
    const ref = /^var\((--[\w-]+)\)$/.exec(value);
    if (!ref) return value.toLowerCase();
    expect(depth, `var() chain too deep resolving ${value}`).toBeLessThan(8);
    const next = own[ref[1]] ?? globals[ref[1]];
    expect(next, `${ref[1]} is not declared`).toBeDefined();
    return resolve(next!, own, depth + 1);
  };

  const declarations = blocks
    .filter((b) => b.decls['--background-app'])
    .map((b) => {
      const mode: WindowCanvasMode = /^\.dark\b/.test(b.selector) ? 'dark' : 'light';
      const family = /data-theme='([\w-]+)'/.exec(b.selector)?.[1] ?? 'parchment';
      return { ...b, mode, family, canvas: resolve(b.decls['--background-app'], b.decls) };
    });

  it('finds the base blocks the page is painted from', () => {
    expect(globals['--color-white'], 'the colour scale is missing from main.css').toBeDefined();
    // The body is what paints the canvas edge to edge; without it there is no
    // "page canvas" for the window to match.
    expect(css).toMatch(/\nbody\s*\{[^}]*background-color:\s*var\(--background-app\)/);
  });

  it.each(['light', 'dark'] as const)(
    'declares a %s canvas for every theme family the app ships',
    (mode) => {
      const families = declarations.filter((d) => d.mode === mode).map((d) => d.family);
      for (const family of THEME_FAMILY_IDS) {
        expect(families, `no ${mode} --background-app for ${family}`).toContain(family);
      }
    }
  );

  it('resolves every --background-app to the native canvas of its family and mode', () => {
    expect(declarations.length).toBeGreaterThanOrEqual(THEME_FAMILY_IDS.length * 2);
    for (const d of declarations) {
      if (!isThemeFamilyId(d.family)) throw new Error(`Unknown family in ${d.selector}`);
      const canvas = windowCanvas({ family: d.family, mode: d.mode });
      expect(canvas).toMatch(/^#[0-9a-f]{6}$/i);
      expect(d.canvas, `${d.selector} --background-app`).toBe(canvas.toLowerCase());
    }
  });
});

/**
 * The main-process half. Each assertion is one option or one guard in `main.ts`
 * whose loss brings the band back or breaks another window, and none of them can
 * fail anywhere but here.
 */
describe('the main-process half, read from main.ts and preload.ts', () => {
  const strip = (text: string) =>
    text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:'"`])\/\/[^\n]*/g, '$1');
  const mainText = readFileSync(join(__dirname, '../main.ts'), 'utf8');
  const main = strip(mainText);
  const preload = strip(readFileSync(join(__dirname, '../preload.ts'), 'utf8'));

  /**
   * ⚠ Parsed, not sliced. This used to cut main.ts from the constructor to the
   * first `webPreferences: {`, so an option written AFTER that block — which is
   * exactly where the launcher's own `vibrancy` sits — was never read, and a
   * `vibrancy` or `transparent` put back there passed every assertion. The
   * TypeScript parser ends the object literal at its real closing brace, whatever
   * is nested in it, and hands back its properties rather than a string to grep.
   */
  const mainAst = ts.createSourceFile('main.ts', mainText, ts.ScriptTarget.Latest, true);
  const collect = <T extends ts.Node>(test: (node: ts.Node) => node is T): T[] => {
    const found: T[] = [];
    const visit = (node: ts.Node) => {
      if (test(node)) found.push(node);
      ts.forEachChild(node, visit);
    };
    visit(mainAst);
    return found;
  };
  const oneline = (node: ts.Node) => node.getText(mainAst).replace(/\s+/g, ' ');

  /** The options object of `const <name> = new BrowserWindow({ … })`, whole. */
  const windowOptions = (name: string): ts.ObjectLiteralExpression => {
    const found = collect(
      (node): node is ts.VariableDeclaration =>
        ts.isVariableDeclaration(node) &&
        ts.isIdentifier(node.name) &&
        node.name.text === name &&
        !!node.initializer &&
        ts.isNewExpression(node.initializer) &&
        node.initializer.expression.getText(mainAst) === 'BrowserWindow'
    );
    expect(found, `exactly one \`const ${name} = new BrowserWindow(…)\``).toHaveLength(1);
    const args = (found[0].initializer as ts.NewExpression).arguments ?? [];
    expect(args, `${name}: one options argument`).toHaveLength(1);
    expect(ts.isObjectLiteralExpression(args[0]), `${name}: options are an object literal`).toBe(
      true
    );
    return args[0] as ts.ObjectLiteralExpression;
  };

  /**
   * One entry's key, as the name the option really sets; a spread is
   * `...<expression>`, and a key whose name only running the code could tell is
   * `[?<source>]`.
   *
   * ⚠ **A key is not its source text.** This used to return the text with quotes
   * trimmed from its ends, so `['vibrancy']: 'window'` came back as
   * `['vibrancy']` and `["transparent"]: true` as `["transparent"]` — each sets
   * exactly the option it names, and each passed "no vibrancy and no
   * transparency" (verified by mutation). A computed key is unwrapped when its
   * expression is a literal, and marked when it is not, so the assertions can
   * refuse what they cannot read instead of reading past it.
   */
  const keyOf = (property: ts.ObjectLiteralElementLike, source: ts.SourceFile): string => {
    if (ts.isSpreadAssignment(property)) return `...${property.expression.getText(source)}`;
    const name = property.name;
    if (ts.isComputedPropertyName(name)) {
      let expression = name.expression;
      while (ts.isParenthesizedExpression(expression)) expression = expression.expression;
      return ts.isStringLiteralLike(expression) || ts.isNumericLiteral(expression)
        ? expression.text
        : `[?${expression.getText(source)}]`;
    }
    return ts.isIdentifier(name) ||
      ts.isPrivateIdentifier(name) ||
      ts.isStringLiteralLike(name) ||
      ts.isNumericLiteral(name)
      ? name.text
      : `[?${name.getText(source)}]`;
  };

  /** Its own top-level entries, by the name each one sets. */
  const topLevel = (options: ts.ObjectLiteralExpression, source = mainAst) =>
    options.properties.map((property) => keyOf(property, source));

  it('reads a key by the name it sets, however it is written', () => {
    const source = ts.createSourceFile(
      'options.ts',
      'const w = new BrowserWindow({ a: 1, "b": 2, [\'c\']: 3, ["d"]: 4, [`e`]: 5, [(\'f\')]: 6, ' +
        'g, h() {}, get i() { return 1; }, 7: 8, [key]: 9, [`j${k}`]: 10, ...rest });',
      ts.ScriptTarget.Latest,
      true
    );
    const literal = (source.statements[0] as ts.VariableStatement).declarationList.declarations[0]
      .initializer as ts.NewExpression;
    expect(topLevel(literal.arguments![0] as ts.ObjectLiteralExpression, source)).toEqual([
      'a',
      'b',
      'c',
      'd',
      'e',
      'f',
      'g',
      'h',
      'i',
      '7',
      '[?key]',
      '[?`j${k}`]',
      '...rest',
    ]);
  });

  const chatWindowOptions = () => windowOptions('mainWindow');

  it('gives the chat window an opaque background that is the app canvas', () => {
    // By the name it sets, so a second, quoted `'backgroundColor'` written after
    // this one — which is the one Electron would use — makes two, not one.
    const background = chatWindowOptions().properties.filter(
      (p) => keyOf(p, mainAst) === 'backgroundColor'
    );
    expect(background, 'exactly one top-level backgroundColor').toHaveLength(1);
    expect(oneline(background[0])).toBe('backgroundColor: windowCanvas(themeAppearanceNow())');
  });

  // ⚠ Either of these puts a colour the app never paints back behind the page:
  // the material over the background, or no background at all. Read from the
  // WHOLE options object, before and after webPreferences alike.
  it('gives the chat window no vibrancy and no transparency', () => {
    const keys = topLevel(chatWindowOptions());
    // The object really was read to its end: webPreferences is inside it, and
    // so is what follows it.
    expect(keys).toContain('webPreferences');
    expect(keys).not.toContain('vibrancy');
    expect(keys).not.toContain('transparent');
    // A spread could carry either key in without naming it here, and so could a
    // key computed at run time.
    expect(keys.filter((k) => k.startsWith('...'))).toEqual([]);
    expect(keys.filter((k) => k.startsWith('[?'))).toEqual([]);
    // Nor put back after construction.
    expect(main).not.toMatch(/\.setVibrancy\(/);
    // The launcher keeps both on purpose — it is a floating chip — and writes
    // `vibrancy` after its webPreferences, so this proves the reader sees an
    // option in exactly the position the old slice could not.
    const launcher = topLevel(windowOptions('launcherWindow'));
    expect(launcher).toContain('vibrancy');
    expect(launcher.indexOf('vibrancy')).toBeGreaterThan(launcher.indexOf('webPreferences'));
  });

  const handler = (channel: string) => {
    const found = collect(
      (node): node is ts.CallExpression =>
        ts.isCallExpression(node) &&
        node.expression.getText(mainAst) === 'ipcMain.on' &&
        ts.isStringLiteral(node.arguments[0]) &&
        node.arguments[0].text === channel
    );
    expect(found, `exactly one ipcMain.on('${channel}', …)`).toHaveLength(1);
    return strip(found[0].getText(mainAst));
  };

  it('uses the validated report for the sender even when other windows already agree', () => {
    const h = handler('theme:appearance');
    expect(h).toMatch(/const report = parseThemeAppearance\(raw\);\s*if \(!report\) return;/);
    expect(h).toContain('setBackgroundColor(windowCanvas(report))');
    expect(h.indexOf('if (!report) return;')).toBeLessThan(h.indexOf('setBackgroundColor'));
    expect(h.indexOf('setBackgroundColor')).toBeLessThan(h.indexOf('announceThemeAppearance()'));
    expect(h).toContain('settings.windowCanvasMode !== report.mode');
    expect(h).toMatch(/settings\.windowCanvasMode = report\.mode;\s*saveSettings\(settings\);/);
  });

  it('takes the saved family for a mode-only report and remembers the validated mode', () => {
    const h = handler('set-window-canvas');
    expect(h).toContain('!isWindowCanvasMode(mode)) return;');
    expect(h).toContain('const { family } = resolveAppearance(null, settings,');
    expect(h).toContain('setBackgroundColor(windowCanvas({ family, mode }))');
    expect(h.indexOf('isWindowCanvasMode(mode)')).toBeLessThan(h.indexOf('setBackgroundColor'));
    expect(h).toMatch(/settings\.windowCanvasMode = mode;\s*saveSettings\(settings\);/);
  });

  it.each(['theme:appearance', 'set-window-canvas'])(
    'only allows a chat window’s main frame to paint its own canvas via %s',
    (channel) => {
      const h = handler(channel);
      expect(h).toMatch(/if \(!isDictationSender\(event\).*\) return;/);
      expect(h).toContain('BrowserWindow.fromWebContents(event.sender)?.setBackgroundColor');
      expect(h.indexOf('isDictationSender(event)')).toBeLessThan(h.indexOf('setBackgroundColor'));
      const guard = main.slice(main.indexOf('function isDictationSender(')).split('\n}')[0];
      expect(guard).toContain('!win.isDestroyed()');
      expect(guard).toContain('windowMap.has(win.id)');
      expect(guard).toContain('win.webContents === event.sender');
      expect(guard).toContain('event.senderFrame === event.sender.mainFrame');
    }
  );

  it('exposes the full report and the legacy mode on the channels main listens on', () => {
    expect(preload).toMatch(
      /setThemeAppearance:\s*\(appearance: ThemeAppearanceReport\) => \{\s*ipcRenderer\.send\('theme:appearance', appearance\);/
    );
    expect(preload).toMatch(
      /setWindowCanvas:\s*\(mode: 'light' \| 'dark'\) => \{\s*ipcRenderer\.send\('set-window-canvas', mode\);/
    );
  });
});
