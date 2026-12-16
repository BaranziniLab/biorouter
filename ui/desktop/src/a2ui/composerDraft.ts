import { createRef, useCallback, useMemo, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { QUICK_LOOKS, type QuickLook } from '../components/artifacts/quickLooks';
import { toastWarning } from '../toasts';
import { VERSION, type Prompt, type RendererAction } from './protocol';

export interface AnswerEditor {
  sessionId: string | null;
  sessionIncarnation?: string;
  append: (text: string) => boolean;
  /** Puts `text` where the paragraph `old` stands in the draft. `false` when no paragraph is `old`. */
  swap?: (old: string, text: string) => boolean;
  canSubmitAlone: (expected: string) => boolean;
  requestSubmit: (expected: string) => boolean;
}

/** What a press says when its words went into the person's draft and were not sent. */
export const ADDED_TO_DRAFT = {
  title: 'Added to your draft',
  msg: 'Review the message in the composer and send it when ready.',
} as const;

/**
 * The draft with its last paragraph that reads exactly `old` changed to `text`, so an answer pressed
 * again takes the place of the one before it. `undefined` when no paragraph reads `old`.
 */
export function swapParagraph(body: string, old: string, text: string): string | undefined {
  if (!old) return undefined;
  for (let at = body.lastIndexOf(old); at >= 0; at = at ? body.lastIndexOf(old, at - 1) : -1) {
    const end = at + old.length;
    if (
      (at === 0 || body.endsWith('\n\n', at)) &&
      (end === body.length || body.startsWith('\n\n', end))
    )
      return body.slice(0, at) + text + body.slice(end);
  }
  return undefined;
}

// References are parsed by the composer and legacy tokens by the daemon.
// Keep selected text legible without turning a label into a command or a chip.
export function literal(value: string) {
  return value
    .replace(/\r\n?/g, '\n')
    .replace(/\p{Cc}/gu, (char) => (char === '\n' || char === '\t' ? char : ''))
    .replace(/[\u200b-\u200f\u2028-\u202e\u2066-\u2069\ufeff]/g, '')
    .replace(/<(\/?(?:biorouter-|tool-output|info-msg|a2ui))/gi, '‹$1')
    .replace(/\/(skill|ext|kb):/gi, '∕$1:')
    .trim()
    .replace(/^\//, '∕');
}

/** A title as it stands in a sentence: one line, at most 80 characters. */
export function spokenTitle(title: string) {
  return [...literal(title).replace(/\s+/g, ' ')].slice(0, 80).join('').trim();
}

const ASK_FIGURE = 'askFigure';
/** The words Ask opens the composer with. */
const aboutFigure = (name: string) => `About “${name}”:`;

function figureAction(
  name: string,
  surfaceId: string,
  context: Record<string, unknown> = {}
): RendererAction {
  return {
    version: VERSION,
    action: {
      name,
      surfaceId,
      sourceComponentId: 'root',
      timestamp: new Date().toISOString(),
      context,
    },
  };
}

/** **Ask about it**: the composer is opened on the figure's name. The person writes the question. */
export function askAboutFigure(
  onPrompt: Prompt,
  { id, key, title, looks, table }: AskedFigure & { key: string }
) {
  const name = spokenTitle(title);
  return onPrompt(
    `${aboutFigure(name)} `,
    figureAction(ASK_FIGURE, key, {
      figure: id,
      title: name,
      looks: [...looks],
      table: table === true,
    }),
    'draft'
  );
}

/** **Use these values** under a figure: what its controls say, as the person's own message. */
export function sendValues(onPrompt: Prompt, key: string, words: string) {
  return onPrompt(literal(words), figureAction('values', key), 'submit');
}

/** What a custom view offers after a press in it. It is written in the composer and never sent. */
export function draftedByFigure(onPrompt: Prompt, key: string, title: string, text: string) {
  return onPrompt(
    literal(`In “${spokenTitle(title)}”\n${text}`),
    figureAction('draft', key),
    'draft'
  );
}

/** The figure a chat's composer was last opened on, for the chips above the field. */
export interface AskedFigure {
  id: string;
  title: string;
  /** The quick looks that change something in it. */
  looks: readonly QuickLook[];
  /** It is a table, which can also be drawn. */
  table?: boolean;
}

const askedFigures = new Map<string, AskedFigure>();
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export function useAskedFigure(sessionId: string | null | undefined): AskedFigure | undefined {
  return useSyncExternalStore(
    subscribe,
    useCallback(() => (sessionId ? askedFigures.get(sessionId) : undefined), [sessionId])
  );
}

/** The figure left the screen: nothing is asked about it any more. */
export function forgetFigure(id: string) {
  const chats = [...askedFigures].filter(([, figure]) => figure.id === id);
  for (const [sessionId] of chats) askedFigures.delete(sessionId);
  if (chats.length) tell();
}

const FIGURE_STARTS = { 'Explain it': 'Explain what this figure shows and how to read it.' };
const TABLE_STARTS = {
  'As a chart': 'Draw this table as the chart that shows it best.',
  'Summarize it': 'Summarize this table in a few sentences.',
  'Explain it': 'Explain what this table shows and how to read it.',
};

/**
 * What is most often asked, by the name of its chip: the draft with that sentence written for the
 * person, after the words that name the figure. Only those the draft does not ask already, and none
 * when it no longer names the figure.
 */
export function quickStarts(draft: string, { title, table }: AskedFigure): [string, string][] {
  const lead = aboutFigure(title);
  const at = draft.lastIndexOf(lead);
  if (at < 0) return [];
  const rest = draft.slice(at + lead.length).trimStart();
  return Object.entries(table ? TABLE_STARTS : FIGURE_STARTS)
    .filter(([, words]) => !rest.includes(words))
    .map(([name, words]) => [
      name,
      `${draft.slice(0, at)}${lead} ${words}${rest.trim() ? ` ${rest}` : ''}`,
    ]);
}

/** Whether the draft is still about the figure, so its chips stand above the field. */
export const namesFigure = (draft: string, { title }: AskedFigure) =>
  draft.includes(aboutFigure(title));

function rememberAsked(sessionId: string | null, { action }: RendererAction) {
  const { figure, title, looks, table } = action.context;
  if (action.name !== ASK_FIGURE || !sessionId) return;
  if (typeof figure !== 'string' || typeof title !== 'string') return;
  const offered = Array.isArray(looks) ? QUICK_LOOKS.filter((look) => looks.includes(look)) : [];
  askedFigures.set(sessionId, { id: figure, title, looks: offered, table: table === true });
  tell();
}

/** The caret goes where the person writes on: after the words, when those wait for more. */
function writeOn(text: string) {
  if (!text.endsWith(' ') || typeof requestAnimationFrame !== 'function') return;
  requestAnimationFrame(() => {
    const field = document.activeElement;
    if (!(field instanceof HTMLTextAreaElement)) return;
    const at = field.value.lastIndexOf(text);
    if (at >= 0) field.setSelectionRange(at + text.length, at + text.length);
  });
}

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function describeValue(value: unknown): string {
  if (value == null) return 'missing';
  if (value === '') return '(empty)';
  if (Array.isArray(value)) return value.map(describeValue).join(', ');
  if (record(value)) return describeValues(value);
  return String(value);
}

function describeValues(values: Record<string, unknown>, included?: Set<string>): string {
  return Object.entries(values)
    .map(([key, value]) => key + ' = ' + describeValue(value))
    .filter((entry) => !included?.has(entry))
    .join(', ');
}

function selectionText(values: Record<string, unknown>) {
  const { columns, rows, rowNumbers, excerpt } = values;
  if (Array.isArray(columns) && Array.isArray(rows))
    return [
      'Row | ' + columns.join(' | '),
      ...rows
        .filter(record)
        .map(({ row, values }) =>
          [row, ...(Array.isArray(values) ? values : [])].map(describeValue).join(' | ')
        ),
    ].join('\n');
  if (Array.isArray(rowNumbers)) return 'Rows ' + rowNumbers.join(', ');
  if (typeof excerpt === 'string') return '“' + excerpt + '”';
  return describeValues(values);
}

export function followUpText(message: string, event: RendererAction): string {
  const { name, context } = event.action;
  const { question, label, fields, title, view, selection, caption, viewState } = context;
  const lines = [message];
  if (name === 'choose' && typeof question === 'string' && label === message) {
    lines[0] = 'For “' + question + '” I choose “' + message + '”.';
  } else if (name === 'reply' && Array.isArray(fields)) {
    for (const field of fields.filter(record))
      lines.push(field.label + ' = ' + describeValue(field.value));
  } else if (
    (name === 'ask' || name === 'askCaption') &&
    typeof title === 'string' &&
    typeof view === 'string' &&
    (record(selection) ||
      record(viewState) ||
      typeof caption === 'string' ||
      message.includes('“' + title + '”'))
  ) {
    if (!message.includes('“' + title + '”')) lines.unshift('In “' + title + '”');
    if (record(selection)) lines.push(selectionText(selection));
    if (typeof caption === 'string' && caption !== (record(selection) && selection.excerpt))
      lines.push(caption);
    if (record(viewState)) {
      const visible = Object.entries(viewState).filter(
        ([, value]) =>
          typeof value === 'string' || typeof value === 'boolean' || typeof value === 'number'
      );
      lines.push(describeValues(Object.fromEntries(visible)));
    }
  } else {
    lines.push(describeValues(context, new Set(message.split('\n'))));
  }
  return literal(lines.filter(Boolean).join('\n'));
}

/** Each pane owns its editor. An old answer can't address a new chat in the same pane. */
export function useAnswerDraft(
  sessionId: string | null,
  sessionIncarnation: string | undefined,
  enabled: boolean
) {
  return useMemo(() => {
    // React clears the previous ref on detachment. A callback retained by an
    // old menu can never address a new binding, even on a round trip A → B → A.
    const editor = createRef<AnswerEditor>();
    if (!enabled) return { editor, prompt: undefined };
    const prompt: Prompt = (message, event, mode) => {
      const current = editor.current;
      if (
        !current ||
        current.sessionId !== sessionId ||
        current.sessionIncarnation !== sessionIncarnation
      )
        return false;
      const text = mode === undefined ? followUpText(message, event) : message;
      // Words that wait for more end in the space the person goes on after.
      const words = mode === 'draft' ? text.replace(/ $/, '') : text;
      if (!words || words !== literal(words)) {
        toastWarning({
          title: 'Check the follow-up',
          msg: 'Use plain text without commands or reference tags.',
        });
        return false;
      }
      if (new TextEncoder().encode(text).length > 8192) {
        toastWarning({
          title: 'Follow-up too long',
          msg: 'Choose a smaller selection or shorten the field values.',
        });
        return false;
      }

      // Only a user pressing Send in the host editor can take this path.
      // Commit the reviewed text in that click, then ask the newly rendered
      // composer for its own enabled Send button. Never defer to an effect.
      const submit = mode === 'submit' && current.canSubmitAlone('');
      const added = submit ? flushSync(() => current.append(text)) : current.append(text);
      if (!added) {
        toastWarning({
          title: 'Follow-up not added',
          msg: 'Use an available message field without a slash command, then try again.',
        });
        return false;
      }
      if (mode === 'draft') {
        writeOn(text);
        rememberAsked(sessionId, event);
      }
      if (mode === 'submit' && !(submit && editor.current?.requestSubmit(text))) {
        toastWarning(ADDED_TO_DRAFT);
      }
      return true;
    };
    return { editor, prompt };
  }, [enabled, sessionId, sessionIncarnation]);
}
