import { allChordsFor, chordFor, chordText, parseChord } from './format';
import {
  COMMANDS,
  SHORTCUT_GROUPS,
  type CommandId,
  type ShortcutSurface,
  type ShortcutSystem,
} from './registry';
import { chordOfAccelerator } from './systemKeys';

/** The keys that work from any app and are Biorouter's on this computer, by command. */
export type GlobalKeys = Partial<Record<CommandId, string>>;

export interface ShortcutRow {
  id: CommandId;
  name: string;
  /** As the list writes it: `⌘T`, or `⌘1 … ⌘8` for a range. */
  key: string;
  /** Every key that does it here, for the search. */
  chords: string[];
}

export interface ShortcutSection {
  id: string;
  label: string;
  rows: ShortcutRow[];
}

/**
 * The list a person opens: the registry's commands that have a key where the person is. A key that
 * works from any app is another app's on some computers, so it is here only when `globalKeys` has it.
 */
export function shortcutSections(
  system: ShortcutSystem,
  surface: ShortcutSurface,
  globalKeys: GlobalKeys = {}
): ShortcutSection[] {
  return SHORTCUT_GROUPS.map(({ id, label }) => {
    const rows: ShortcutRow[] = [];
    let range: string | undefined;
    for (const command of COMMANDS) {
      if (command.group !== id || !command.listed) continue;
      if (command.owner === 'global') {
        const held = surface === 'desktop' ? globalKeys[command.id] : undefined;
        if (!held) continue;
        const chord = chordOfAccelerator(held, system);
        rows.push({
          id: command.id,
          name: command.label,
          key: chord ? chordText(chord, system) : held,
          chords: chord ? [chord] : [],
        });
        continue;
      }
      const shown = chordFor(command, system, surface);
      if (!shown) continue;
      const key = chordText(shown, system);
      const chords = [...allChordsFor(command, system, surface)];
      const first = rows[rows.length - 1];
      if (command.range && command.range === range) {
        first.key = `${chordText(first.chords[0], system)} … ${key}`;
        first.chords.push(...chords);
      } else {
        rows.push({ id: command.id, name: command.range ?? command.label, key, chords });
      }
      range = command.range;
    }
    return { id, label, rows };
  }).filter(({ rows }) => rows.length > 0);
}

// ---------------------------------------------------------------------------
// The search
// ---------------------------------------------------------------------------

/** What a person types for a modifier, and the sign that is drawn for it. */
const MODIFIER_WORDS: Readonly<Record<string, string>> = {
  cmd: 'Cmd',
  command: 'Cmd',
  '⌘': 'Cmd',
  ctrl: 'Ctrl',
  control: 'Ctrl',
  '⌃': 'Ctrl',
  alt: 'Alt',
  option: 'Alt',
  opt: 'Alt',
  '⌥': 'Alt',
  shift: 'Shift',
  '⇧': 'Shift',
};

/** Names of a key that differ from the registry's. */
const KEY_WORDS: Readonly<Record<string, readonly string[]>> = {
  Enter: ['return'],
  Plus: ['+'],
};

/** The query in words: `⇧⌘T`, `ctrl+k` and `cmd k` are modifiers and a key. */
const wordsOf = (query: string) =>
  query
    .toLowerCase()
    .replace(/[⌘⌃⌥⇧]/g, ' $& ')
    .replace(/(\S)\+/g, '$1 ')
    .split(/\s+/)
    .filter(Boolean);

const startsWord = (text: string, word: string) =>
  text
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .some((one) => one.startsWith(word));

function keyStarts(key: string, typed: string): boolean {
  return [key.toLowerCase(), ...(KEY_WORDS[key] ?? [])].some((name) => name.startsWith(typed));
}

/**
 * The rows a search finds. A modifier makes it a search for a key: "cmd k" and "ctrl k". Any other
 * words are looked for in the name, the group and the key, and all of them must be there.
 */
export function findShortcuts(sections: ShortcutSection[], query: string): ShortcutSection[] {
  const words = wordsOf(query);
  if (words.length === 0) return sections;
  const modifiers = words.map((word) => MODIFIER_WORDS[word]).filter(Boolean);
  const rest = words.filter((word) => !MODIFIER_WORDS[word]);

  const hasKey = ({ chords }: ShortcutRow) =>
    chords.some((chord) => {
      const { modifiers: held, key } = parseChord(chord);
      return (
        modifiers.every((modifier) => (held as readonly string[]).includes(modifier)) &&
        keyStarts(key, rest.join(''))
      );
    });
  const hasWords = ({ name, chords }: ShortcutRow, group: string) =>
    words.every(
      (word) =>
        startsWord(name, word) ||
        startsWord(group, word) ||
        chords.some((chord) => keyStarts(parseChord(chord).key, word))
    );

  return sections
    .map((section) => ({
      ...section,
      rows: section.rows.filter((row) =>
        modifiers.length > 0 ? hasKey(row) : hasWords(row, section.label)
      ),
    }))
    .filter(({ rows }) => rows.length > 0);
}
