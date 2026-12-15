#!/usr/bin/env node
/**
 * Keyboard shortcut tables.
 *
 *   npm run shortcuts          write the tables into the two pages
 *   npm run check:shortcuts    fail if either page is stale
 *
 * Every chord is in `src/shortcuts/registry.ts` and every menu letter in `src/shortcuts/menuKeys.ts`.
 * This reads them and writes between markers, and leaves the rest of each page alone:
 *
 *   docs/desktop-ui/keyboard-shortcuts.md   SHORTCUTS:MENU-LETTERS, SHORTCUTS:APP, SHORTCUTS:SERVED,
 *                                           SHORTCUTS:OTHER-MENU-LETTERS
 *   docs/website/pages/app.html             SHORTCUTS:WEBSITE
 *
 * A block starts at `<!-- SHORTCUTS:APP -->` and ends at `<!-- /SHORTCUTS:APP -->`. In a page that
 * has only the first, the script adds the second. `landing/docs.html` is built from the website
 * page by `landing/scripts/assemble-docs.mjs`, so run that after this one.
 *
 * Node 24 loads the `.ts` files as they are. That holds while they import nothing at run time.
 */
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { dirname, join, relative } from 'node:path';

const { COMMANDS, SHORTCUT_GROUPS } = await import('../src/shortcuts/registry.ts');
const { FIXED_ACTIONS, MENU_ACTION_NAMES, MENU_KEYS } =
  await import('../src/shortcuts/menuKeys.ts');
const { chordText, chordWords } = await import('../src/shortcuts/format.ts');

const desktop = join(dirname(fileURLToPath(import.meta.url)), '..');
const repo = join(desktop, '..', '..');

/* ── the rows ── */

const documented = COMMANDS.filter((command) => command.documented !== false);

/** Commands with one `range` as one row, from the first of them to the last. */
function rows(commands) {
  const out = [];
  for (const command of commands) {
    const row = command.range ? out.find((other) => other.label === command.range) : undefined;
    if (row) row.last = command;
    else out.push({ label: command.range ?? command.label, first: command, last: command });
  }
  return out;
}

const CHOSEN = 'Chosen in Settings';

/** A row's key on one system, or the first and the last of a range. Empty when it has none. */
function keyCell({ first, last }, keyOf, spell) {
  const from = keyOf(first);
  if (!from) return first.suggested ? CHOSEN : '';
  return first === last ? spell(from) : `${spell(from)} to ${spell(keyOf(last))}`;
}

const mac = (chord) => chordText(chord, 'mac');
const other = (chord) => chordText(chord, 'windows');

function alsoCell({ first }) {
  const onMac = (first.also?.mac ?? []).map(mac).join(' or ');
  const elsewhere = (first.also?.windows ?? []).map(other).join(' or ');
  if (onMac && elsewhere) return `${onMac}, ${elsewhere}`;
  if (onMac) return `${onMac} on macOS`;
  return elsewhere && `${elsewhere} on Windows and Linux`;
}

/* ── Markdown ── */

const cell = (text) => text.replace(/([\\`|])/g, '\\$1');
const line = (cells) => `| ${cells.map(cell).join(' | ')} |`;
const table = (head, body) =>
  [line(head), `| ${head.map(() => '---').join(' | ')} |`, ...body.map(line)].join('\n');

/** A row for each letter, with every action that has it. */
function lettersTable(actions) {
  const letters = new Map();
  for (const action of actions) {
    const key = MENU_KEYS[action];
    letters.set(key, [...(letters.get(key) ?? []), MENU_ACTION_NAMES[action]]);
  }
  return table(
    ['Letter', 'Action'],
    [...letters].map(([key, names]) => [key === 'Backspace' ? '⌫' : key, names.join('; ')])
  );
}

/** The letters that mean one thing in the whole app. */
export const menuLettersTable = () => lettersTable(FIXED_ACTIONS);

/** Every other letter. Several actions can have one, each in menus of its own. */
export const otherMenuLettersTable = () =>
  lettersTable(Object.keys(MENU_KEYS).filter((action) => !FIXED_ACTIONS.includes(action)));

export function appTables() {
  const inTerminal = (command) => command.when === 'terminal';
  const sections = [
    ...SHORTCUT_GROUPS.map(({ id, label }) => [
      label,
      documented.filter((command) => command.group === id && !inTerminal(command)),
    ]),
    ['While the terminal has focus', documented.filter(inTerminal)],
  ];
  return sections
    .map(([label, commands]) => {
      const body = rows(commands).map((row) => [
        row.label,
        keyCell(row, (command) => command.keys.mac, mac),
        keyCell(row, (command) => command.keys.windows, other),
        alsoCell(row),
      ]);
      return `### ${label}\n\n${table(['Action', 'macOS', 'Windows and Linux', 'Also works'], body)}`;
    })
    .join('\n\n');
}

export function servedTable() {
  const served = documented.filter((command) => command.served);
  return table(
    ['Action', 'On a Mac', 'On Windows and Linux'],
    rows(served).map((row) => [
      row.label,
      keyCell(row, (command) => command.served.mac, mac),
      keyCell(row, (command) => command.served.other, other),
    ])
  );
}

/* ── the website ── */

const html = (text) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const kbd = (system) => (chord) => `<kbd>${html(chordWords(chord, system))}</kbd>`;

export function websiteTable() {
  const listed = rows(documented.filter((command) => command.listed));
  const body = listed.map((row) => {
    const cells = [
      html(row.label),
      keyCell(row, (command) => command.keys.mac, kbd('mac')) || 'None',
      keyCell(row, (command) => command.keys.windows, kbd('windows')) || 'None',
    ];
    return `    <tr>${cells.map((text) => `<td>${text}</td>`).join('')}</tr>`;
  });
  return [
    '<div class="doc-table-scroll"><table>',
    '  <thead><tr><th>Action</th><th>macOS</th><th>Windows and Linux</th></tr></thead>',
    '  <tbody>',
    ...body,
    '  </tbody>',
    '</table></div>',
  ].join('\n');
}

/* ── the pages ── */

const PAGES = [
  {
    path: join(repo, 'docs/desktop-ui/keyboard-shortcuts.md'),
    blocks: {
      'SHORTCUTS:MENU-LETTERS': menuLettersTable,
      'SHORTCUTS:APP': appTables,
      'SHORTCUTS:SERVED': servedTable,
      'SHORTCUTS:OTHER-MENU-LETTERS': otherMenuLettersTable,
    },
    gap: '\n\n',
  },
  {
    path: join(repo, 'docs/website/pages/app.html'),
    blocks: { 'SHORTCUTS:WEBSITE': websiteTable },
    gap: '\n',
  },
];

/** The page with each block written, and the markers it does not have. */
export function fillPage(text, blocks, gap) {
  const missing = [];
  for (const [name, render] of Object.entries(blocks)) {
    const open = `<!-- ${name} -->`;
    const close = `<!-- /${name} -->`;
    const start = text.indexOf(open);
    if (start < 0) {
      missing.push(name);
      continue;
    }
    const after = start + open.length;
    const end = text.indexOf(close, after);
    const rest = text.slice(end < 0 ? after : end + close.length);
    text = `${text.slice(0, after)}${gap}${render()}${gap}${close}${rest}`;
  }
  return { text, missing };
}

async function main() {
  const check = process.argv.includes('--check');
  let failed = 0;
  for (const { path, blocks, gap } of PAGES) {
    const name = relative(repo, path);
    const existing = await readFile(path, 'utf8').catch(() => null);
    if (existing === null) {
      console.error(`MISSING: ${name} does not exist.`);
      failed++;
      continue;
    }
    const { text, missing } = fillPage(existing, blocks, gap);
    for (const marker of missing) {
      console.error(`MISSING: ${name} has no <!-- ${marker} --> marker.`);
      failed++;
    }
    if (text === existing) continue;
    if (check) {
      console.error(`STALE: ${name}`);
      failed++;
    } else {
      await writeFile(path, text);
      console.log(`wrote ${name}`);
    }
  }
  if (failed) {
    console.error(
      check ? '\nRun `npm run shortcuts` in ui/desktop.' : '\nAdd the page and its markers first.'
    );
    process.exitCode = 1;
    return;
  }
  console.log(`OK: the shortcut tables are current (${documented.length} commands)`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
