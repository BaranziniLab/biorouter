// @vitest-environment node
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import ts from 'typescript';
import { beforeAll, describe, expect, it } from 'vitest';

import { CHORDS_TODO } from './censusTodo/chords';
import { MENUS_TODO } from './censusTodo/menus';
import { ACTION_MENUS, MENU_PLUMBING, VALUE_LISTS } from './menuCensus';
import { MENU_KEYS } from './menuKeys';

/**
 * Reads the source of the app for what TypeScript cannot hold: a menu nobody listed, an item with
 * no `action` or with one its menu does not list, and a chord spelled or answered outside
 * `registry.ts`.
 *
 * It reads syntax, not text, so a comment never counts. `censusTodo/` holds the files that are not
 * converted yet.
 */

const SRC = join(__dirname, '..');

const sourceFiles = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    return /\.tsx?$/.test(entry.name) && !/\.(test|spec|fixture|gen|d)\.tsx?$/.test(entry.name)
      ? [path]
      : [];
  });

const MENU_MODULES = /\/(dropdown-menu|context-menu|row-actions|ChatRowContextMenu|menu-key)$/;
const RADIX_MENUS = /^@radix-ui\/react-(dropdown|context)-menu$/;
/** The names that draw a menu or an item. A class name or a lone button from the same file is not
 * one. */
const MENU_NAMES =
  /^(DropdownMenu(?!Trigger$).*|ContextMenu(?!Trigger$).*|RowActions|RowContextMenu|RowActionItem|RowActionMenuItems|RowContextMenuItems|ChatRowContextMenu.*|ChatRowMenu.*)$/;
const PASSED_ON = /^(PageHeaderMenu|ProviderRowMenu)$/;

const MENU_ITEMS =
  /^(DropdownMenuItem|DropdownMenuCheckboxItem|DropdownMenuSubTrigger|ContextMenuItem)$/;

const CHORD_TEXT =
  /[⌘⌥⇧⌃⌫]|\b(?:CmdOrCtrl|CommandOrControl|Command|Cmd|Control|Ctrl|Option|Alt|Meta|Shift)\+(?!fn\b)/i;

/** Keydown listeners that answer no chord, and why each is there. */
const OTHER_LISTENERS: Readonly<Record<string, string>> = {
  'components/artifacts/AnnotationOverlay.tsx': 'Escape, and the keys held while an area is drawn',
  'components/bottom_menu/BottomMenuAlertPopover.tsx': 'Escape',
  'components/chatGroups/useTabDragReorder.ts': 'Escape drops the tab being dragged',
  'components/crew/channel/ChannelHeader.tsx': 'Tab, to know how focus moved',
  'components/crew/onboarding/fields.tsx': 'any key, to stop taking the focus back',
  'components/crew/sidebar/WorkspaceMenu.tsx': 'any key, to know whether the keyboard is in use',
  'components/knowledge/graph/EdgePreview.tsx': 'Escape',
  'components/knowledge/graph/NodePreview.tsx': 'Escape',
  'components/settings/SettingsView.tsx': 'Escape',
  'components/ui/AppTooltipLayer.tsx': 'Escape',
  'components/ui/Select.tsx': 'Escape in an open list',
  'components/ui/Tooltip.tsx': 'Tab, to know how focus moved',
  'components/ui/inputTrail.ts': 'any key, to know whether the keyboard is in use',
  'hooks/useEscapeKey.ts': 'Escape',
};

/** A modifier read with the platform for something other than a shortcut. */
const OTHER_PLATFORM_READS: Readonly<Record<string, string>> = {
  'components/bottom_menu/DirSwitcher.tsx': '⌘-click on the folder, the one modifier click',
};

/** A chord in a string that is not one of the app's. */
const OTHER_CHORD_TEXT: Readonly<Record<string, string>> = {
  'browser/agent/keys.ts': 'the keys an agent presses in a web page',
};

const KEY_OF: ReadonlyMap<string, string> = new Map(Object.entries(MENU_KEYS));

interface Found {
  menu: boolean;
  /** Menu items with no `action`, as "line: what". */
  unnamed: string[];
  /** The actions its items name, with the line. An item that passes one on (`action={item.action}`)
   * names none. */
  actions: { action: string; at: string }[];
  /** Items written side by side whose actions have one key. */
  clashes: string[];
  listener: boolean;
  aria: boolean;
  text: string[];
  platform: boolean;
  accelerator: boolean;
}

const WORTH_READING =
  /menu|row-actions|keydown|keypress|aria-keyshortcuts|platform|accelerator|globalShortcut|[⌘⌥⇧⌃⌫]|(?:Cmd|Ctrl|Control|Command|Option|Alt|Meta|Shift)\+/i;

const read = (path: string): Found => readSource(path, readFileSync(path, 'utf8'));

function readSource(path: string, text: string): Found {
  const found: Found = {
    menu: false,
    unnamed: [],
    actions: [],
    clashes: [],
    listener: false,
    aria: false,
    text: [],
    platform: false,
    accelerator: false,
  };
  if (!WORTH_READING.test(text)) return found;
  const file = ts.createSourceFile(
    path,
    text,
    ts.ScriptTarget.Latest,
    true,
    path.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS
  );

  let listens = false;
  let asksMatch = false;
  let spellsAria = false;
  let readsFormat = false;
  let readsPlatform = false;
  let readsModifier = false;

  const hasString = (node: ts.Node): boolean =>
    ts.isStringLiteralLike(node) ||
    ts.isTemplateExpression(node) ||
    Boolean(ts.forEachChild(node, (child) => hasString(child) || undefined));
  const at = (node: ts.Node, what: string) =>
    `${file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1}: ${what}`;

  /** Every string an expression can give: `on ? 'open' : 'use'` gives two, a name gives none. */
  const strings = (node: ts.Node | undefined): string[] => {
    if (!node) return [];
    if (ts.isStringLiteralLike(node)) return [node.text];
    if (ts.isConditionalExpression(node)) {
      return [...strings(node.whenTrue), ...strings(node.whenFalse)];
    }
    if (ts.isBinaryExpression(node)) {
      const operator = node.operatorToken.kind;
      if (operator === ts.SyntaxKind.AmpersandAmpersandToken) return strings(node.right);
      return operator === ts.SyntaxKind.BarBarToken ||
        operator === ts.SyntaxKind.QuestionQuestionToken
        ? [...strings(node.left), ...strings(node.right)]
        : [];
    }
    return ts.isJsxExpression(node) ||
      ts.isParenthesizedExpression(node) ||
      ts.isAsExpression(node) ||
      ts.isSatisfiesExpression(node) ||
      ts.isNonNullExpression(node)
      ? strings(node.expression)
      : [];
  };

  /** The list or element the items are written in, and the keys taken there. */
  const taken = new Map<ts.Node, Map<string, string>>();
  const nameActions = (item: ts.Node, value: ts.Node | undefined) => {
    const named = strings(value);
    found.actions.push(...named.map((action) => ({ action, at: at(item, action) })));
    const list = (ts.isJsxOpeningElement(item) ? item.parent : item).parent;
    // Anywhere else it may never be there with the next one: `on ? <Item /> : <Item />`.
    if (!ts.isArrayLiteralExpression(list) && !ts.isJsxElement(list) && !ts.isJsxFragment(list)) {
      return;
    }
    const keys = taken.get(list) ?? new Map<string, string>();
    taken.set(list, keys);
    const own = new Map(named.map((action) => [KEY_OF.get(action), action]));
    for (const [key, action] of own) {
      if (!key) continue;
      const other = keys.get(key);
      if (other) found.clashes.push(at(item, `${other} and ${action} are both ${key}`));
      keys.set(key, action);
    }
  };

  const attributeNames = (attributes: ts.JsxAttributes) =>
    attributes.properties.map((attribute) =>
      ts.isJsxAttribute(attribute) ? attribute.name.getText(file) : '...'
    );

  const visit = (node: ts.Node): void => {
    if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
      const from = node.moduleSpecifier.text;
      const bindings = node.importClause?.namedBindings;
      const names =
        bindings && ts.isNamedImports(bindings)
          ? bindings.elements.map((element) => (element.propertyName ?? element.name).text)
          : [];
      if (RADIX_MENUS.test(from)) found.menu = true;
      if (MENU_MODULES.test(from) && names.some((name) => MENU_NAMES.test(name))) found.menu = true;
      if (names.some((name) => PASSED_ON.test(name))) found.menu = true;
      if (/shortcuts\/match$/.test(from)) asksMatch = true;
      if (/shortcuts\/format$/.test(from)) readsFormat = true;
    }

    if (ts.isJsxOpeningLikeElement(node)) {
      const tag = node.tagName.getText(file);
      const names = attributeNames(node.attributes);
      const valueOf = (name: string) =>
        node.attributes.properties.find(
          (attribute): attribute is ts.JsxAttribute =>
            ts.isJsxAttribute(attribute) && attribute.name.getText(file) === name
        )?.initializer;
      const roleText = valueOf('role')?.getText(file) ?? '';
      if (/['"`]menu/.test(roleText)) found.menu = true;
      if (MENU_ITEMS.test(tag)) {
        if (names.includes('action')) nameActions(node, valueOf('action'));
        else if (!names.includes('...')) found.unnamed.push(at(node, `<${tag}>`));
      }
      // An item of a menu built by hand: `{...menuKeyProps('attach')}`.
      for (const attribute of node.attributes.properties) {
        if (!ts.isJsxSpreadAttribute(attribute) || !ts.isCallExpression(attribute.expression)) {
          continue;
        }
        const { expression, arguments: given } = attribute.expression;
        if (expression.getText(file) === 'menuKeyProps') nameActions(node, given[0]);
      }
      if (
        /['"`]menuitem(checkbox)?['"`]/.test(roleText) &&
        !node.attributes.getText(file).includes('menuKeyProps(')
      ) {
        found.unnamed.push(at(node, `<${tag} role="menuitem">`));
      }
    }

    // `{ label, onSelect }` is an item of `RowActions`, or of the chat menu.
    if (ts.isObjectLiteralExpression(node)) {
      const names = node.properties.map((property) =>
        ts.isSpreadAssignment(property) ? '...' : (property.name?.getText(file) ?? '')
      );
      if (
        names.includes('label') &&
        names.includes('onSelect') &&
        !names.includes('action') &&
        !names.includes('...')
      ) {
        found.unnamed.push(at(node, '{ label, onSelect }'));
      }
      if (names.includes('label') && (names.includes('onSelect') || names.includes('run'))) {
        for (const property of node.properties) {
          if (ts.isPropertyAssignment(property) && property.name.getText(file) === 'action') {
            nameActions(node, property.initializer);
          }
        }
      }
    }

    if (
      ts.isCallExpression(node) &&
      /(^|\.)addEventListener$/.test(node.expression.getText(file)) &&
      /^['"`]key(down|press)['"`]$/.test(node.arguments[0]?.getText(file) ?? '')
    ) {
      listens = true;
    }
    if (
      (ts.isJsxAttribute(node) || ts.isPropertyAssignment(node)) &&
      /^['"]?aria-keyshortcuts['"]?$/.test(node.name.getText(file))
    ) {
      spellsAria = true;
    }
    if (
      (ts.isStringLiteralLike(node) ||
        ts.isTemplateHead(node) ||
        ts.isTemplateMiddle(node) ||
        ts.isTemplateTail(node) ||
        ts.isJsxText(node)) &&
      CHORD_TEXT.test(node.text)
    ) {
      found.text.push(at(node, JSON.stringify(node.text.trim().slice(0, 60))));
    }
    if (ts.isPropertyAccessExpression(node)) {
      const name = node.name.text;
      if (name === 'platform' && /electron$/.test(node.expression.getText(file))) {
        readsPlatform = true;
      }
      if (name === 'metaKey' || name === 'ctrlKey') readsModifier = true;
    }
    if (
      ts.isPropertyAssignment(node) &&
      node.name.getText(file) === 'accelerator' &&
      hasString(node.initializer)
    ) {
      found.accelerator = true;
    }
    if (
      ts.isCallExpression(node) &&
      /globalShortcut\.register$/.test(node.expression.getText(file)) &&
      node.arguments[0] &&
      hasString(node.arguments[0])
    ) {
      found.accelerator = true;
    }
    ts.forEachChild(node, visit);
  };
  visit(file);

  found.listener = listens && !asksMatch;
  found.aria = spellsAria && !readsFormat;
  found.platform = readsPlatform && readsModifier;
  return found;
}

const actionFiles = new Set(ACTION_MENUS.flatMap(({ files }) => files));

/** Every source file by its path in `src`, with `/` on every system. `shortcuts/` is the one place
 * a chord is written, so it is not read. */
const census = new Map<string, Found>();

beforeAll(() => {
  for (const path of sourceFiles(SRC)) {
    const name = relative(SRC, path).split(sep).join('/');
    if (/^(shortcuts|test)\//.test(name)) continue;
    census.set(name, read(path));
  }
});

const filesWhere = (has: (found: Found) => boolean): string[] =>
  [...census].filter(([, found]) => has(found)).map(([name]) => name);

describe('every menu is listed', () => {
  it('finds the menus it knows, so an empty answer is not a pass', () => {
    const menus = filesWhere((found) => found.menu);
    expect(menus).toContain('components/ui/row-actions.tsx');
    expect(menus).toContain('components/chats/ChatRowContextMenu.tsx');
    expect(menus).toContain('components/composer/ComposerPlusMenu.tsx');
    expect(menus.length).toBeGreaterThan(50);
  });

  it('has each file that uses a menu in one of the three lists of menuCensus.ts', () => {
    const listed = new Set([...actionFiles, ...Object.keys(VALUE_LISTS), ...MENU_PLUMBING]);
    const unlisted = filesWhere((found) => found.menu).filter((name) => !listed.has(name));
    expect(unlisted, 'add each to shortcuts/menuCensus.ts').toEqual([]);
  });

  it('lists files that exist', () => {
    const named = [...actionFiles, ...Object.keys(VALUE_LISTS), ...MENU_PLUMBING, ...MENUS_TODO];
    expect(named.filter((name) => !existsSync(join(SRC, name)))).toEqual([]);
    expect(MENUS_TODO.filter((name) => !actionFiles.has(name))).toEqual([]);
  });

  it('has an action on every item of a converted menu', () => {
    const converted = [...actionFiles].filter((name) => !MENUS_TODO.includes(name));
    const unnamed = converted.flatMap((name) =>
      (census.get(name)?.unnamed ?? []).map((item) => `${name}:${item}`)
    );
    expect(unnamed, 'give it an action from shortcuts/menuKeys.ts, or action={null}').toEqual([]);
  });

  // `menuKeys.test.ts` finds two items with one key in the lists of menuCensus.ts, so the lists
  // have to say what the items say. A file not converted yet is held to this too.
  it('lists every action an item names', () => {
    const unlisted = [...census].flatMap(([name, { actions }]) => {
      const listed = new Set<string>(
        ACTION_MENUS.filter(({ files }) => files.includes(name)).flatMap((menu) => menu.actions)
      );
      return actions.filter(({ action }) => !listed.has(action)).map(({ at }) => `${name}:${at}`);
    });
    expect(unlisted, 'add it to its menu in shortcuts/menuCensus.ts').toEqual([]);
  });

  // A file with two menus has one list of actions for both, so the items themselves are read too.
  it('has no two items with one key side by side', () => {
    const clashes = [...census].flatMap(([name, found]) =>
      found.clashes.map((clash) => `${name}:${clash}`)
    );
    expect(clashes, 'give one of them another action').toEqual([]);
  });
});

describe('a chord is written once, in registry.ts', () => {
  const rules = [
    [
      'listener',
      'a keydown listener asks shortcuts/match.ts',
      (found: Found) => found.listener,
      Object.keys(OTHER_LISTENERS),
    ],
    [
      'aria',
      'aria-keyshortcuts comes from shortcuts/format.ts',
      (found: Found) => found.aria,
      ['components/ui/menu-key.tsx'] as string[],
    ],
    [
      'text',
      'no string spells a chord',
      (found: Found) => found.text.length > 0,
      Object.keys(OTHER_CHORD_TEXT),
    ],
    [
      'platform',
      'a key handler does not read window.electron.platform',
      (found: Found) => found.platform,
      Object.keys(OTHER_PLATFORM_READS),
    ],
    [
      'accelerator',
      'an accelerator is not a string',
      (found: Found) => found.accelerator,
      [] as string[],
    ],
  ] as const;

  it.each(rules)('%s: %s', (kind, _rule, has, allowed) => {
    const todo: readonly string[] = CHORDS_TODO[kind];
    const found = filesWhere(has);
    const detail = (name: string) =>
      kind === 'text' ? `${name}:${census.get(name)?.text.join(', ')}` : name;
    expect(
      found.filter((name) => !todo.includes(name) && !allowed.includes(name)).map(detail),
      'read it from shortcuts/ instead'
    ).toEqual([]);
    // A line nothing needs any more would let the fault come back.
    expect(
      todo.filter((name) => !found.includes(name)),
      'remove these lines from shortcuts/censusTodo/chords.ts'
    ).toEqual([]);
    expect(
      allowed.filter((name) => !found.includes(name)),
      'remove these lines from census.test.ts'
    ).toEqual([]);
  });
});

describe('the census sees each fault', () => {
  const seen = (source: string): Found => readSource('example.tsx', source);

  it('a menu, and an item with no action', () => {
    const found = seen(`
      import { DropdownMenuItem } from './ui/dropdown-menu';
      export const A = () => <><DropdownMenuItem>One</DropdownMenuItem><DropdownMenuItem action={null}>Two</DropdownMenuItem></>;
      export const rows = [{ label: 'Three', onSelect() {} }, { label: 'Four', action: 'copy', onSelect() {} }];
      export const B = () => <button role="menuitem">Five</button>;
    `);
    expect(found.menu).toBe(true);
    expect(found.unnamed).toEqual([
      '3: <DropdownMenuItem>',
      '4: { label, onSelect }',
      '5: <button role="menuitem">',
    ]);
  });

  it('the action of each item, however it is written', () => {
    const found = seen(`
      import { DropdownMenuItem } from './ui/dropdown-menu';
      export const A = () => <><DropdownMenuItem action="copy">One</DropdownMenuItem><DropdownMenuItem action={on === 'x' ? 'open' : null} /></>;
      export const rows = [{ label: 'Two', action: 'bogus' as never, onSelect() {} }, { label: 'Three', action: wide && 'edit', run() {} }];
      export const B = () => <button role="menuitem" {...menuKeyProps('attach')}>Four</button>;
      export const C = () => rows.map((row) => <DropdownMenuItem action={row.action}>{row.label}</DropdownMenuItem>);
      export const D = () => <Card action="save" />;
    `);
    expect(found.actions.map(({ at }) => at)).toEqual([
      '3: copy',
      '3: open',
      '4: bogus',
      '4: edit',
      '5: attach',
    ]);
    expect(found.clashes).toEqual([]);
  });

  it('two items with one key, side by side and not in two menus', () => {
    const found = seen(`
      import { DropdownMenuItem } from './ui/dropdown-menu';
      export const A = () => <><DropdownMenuItem action="archive">One</DropdownMenuItem><DropdownMenuItem action="attach" /></>;
      export const row = [{ label: 'Two', action: 'run', onSelect() {} }, { label: 'Three', action: 'new', onSelect() {} }];
      export const add = [{ label: 'Four', action: 'new', onSelect() {} }];
      export const either = [{ label: 'Five', action: on ? 'run' : 'new', onSelect() {} }];
      export const B = () => <>{on ? <DropdownMenuItem action="run" /> : <DropdownMenuItem action="new" />}</>;
    `);
    expect(found.clashes).toEqual([
      '3: archive and attach are both A',
      '4: run and new are both N',
    ]);
  });

  it('a class name from a menu file is not a menu', () => {
    expect(seen(`import { MENU_ROW_CLASS_NAME } from './ui/dropdown-menu';`).menu).toBe(false);
  });

  it('a chord in a string and not in a comment, and not a key held with fn', () => {
    expect(seen(`// ⌘K\nexport const a = 1;`).text).toEqual([]);
    expect(seen(`export const a = 'Control+fn';`).text).toEqual([]);
    expect(seen('export const a = `Search ${1} · Ctrl+K`;').text).toHaveLength(1);
    expect(seen(`export const a = <p>Press ⌘K</p>;`).text).toHaveLength(1);
  });

  it('a listener, unless it asks match.ts', () => {
    const listener = `window.addEventListener('keydown', () => {});`;
    expect(seen(listener).listener).toBe(true);
    expect(seen(`import { matches } from '../shortcuts/match';\n${listener}`).listener).toBe(false);
    expect(seen(`window.addEventListener('keyup', () => {});`).listener).toBe(false);
  });

  it('an accelerator given a string, however it is chosen', () => {
    expect(seen(`export const a = { accelerator: mac ? 'Cmd+N' : 'Ctrl+N' };`).accelerator).toBe(
      true
    );
    expect(seen(`globalShortcut.register('Cmd+G', run);`).accelerator).toBe(true);
    expect(
      seen(`export const a = { accelerator: shortcutAccelerator(command, system) };`).accelerator
    ).toBe(false);
  });

  it('a key handler that reads the platform', () => {
    expect(
      seen(`export const f = (e) => window.electron?.platform === 'darwin' && e.metaKey;`).platform
    ).toBe(true);
  });
});
