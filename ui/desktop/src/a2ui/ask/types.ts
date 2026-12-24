/**
 * What Biorouter can ask a person inside an answer, as plain data.
 *
 * One `Ask` is one block with one Send: a form, or one to three questions. It is built once, from an
 * A2UI surface (`ask.ts`) or from another server's JSON Schema (`fromJsonSchema.ts`), with every word
 * already cleaned, so what is drawn is what is sent.
 */

/** Where an ask stands. `soon`: it can be filled in, and sent when the reply ends. */
export type AskState = 'open' | 'soon' | 'waiting' | 'closed';

/** The ten small drawings a choice may carry. The app draws them; they are never a picture from a model. */
export const SKETCHES = [
  'bar',
  'line',
  'scatter',
  'box',
  'histogram',
  'heatmap',
  'volcano',
  'survival',
  'network',
  'table',
] as const;
export type Sketch = (typeof SKETCHES)[number];

/** `value` only feeds a chart (`Controls`). A person's answer is always the label. */
export type Option =
  | string
  | number
  | {
      label: string;
      note?: string;
      value?: string | number;
      /** A place in the figure palette, 1 to 6. */
      color?: number;
      sketch?: Sketch;
    };

/** One field, with the keys of its type as the A2UI catalog names them (`options`, `min`, `rows` …). */
export interface AskField {
  name: string;
  label: string;
  type: 'choice' | 'number' | 'text' | 'boolean' | 'date' | 'table' | 'file';
  [key: string]: unknown;
}

/** Two or three Questions in one block are one Ask. */
export interface Ask {
  key: string;
  title?: string;
  note?: string;
  /** The extension that asks, when it is not Biorouter itself. */
  server?: string;
  fields: AskField[];
  kind: 'question' | 'form';
  /** It cannot be sent, only skipped: it needs something Biorouter does not ask for. */
  skipOnly?: boolean;
}

/**
 * What the person has filled in, by field name. A field nobody filled has no entry.
 *
 * - `choice`: a label, or {@link OtherWords}; a list of them when several may be chosen
 * - `number`: a number, or two for a range; the typed text while it is not a number yet
 * - `text`, `file`: the words; `boolean`: true or false
 * - `date`: `2026-11-02`, or two for a range
 * - `table`: the names (first column) of the picked rows, or the changed cells by row and column
 */
export interface Answer {
  values: Record<string, unknown>;
  /** Whether **More options** was opened. Fields behind it are sent only then. */
  moreOpened: boolean;
}

/** The person's own words, typed at **Something else**. */
export interface OtherWords {
  other: string;
}

/** The most an answer may hold, in UTF-8 bytes. The composer's own limit is 8,192. */
export const MAX_ANSWER_BYTES = 7600;

/** What every field's control gets from the block around it. */
export interface FieldProps<V = unknown> {
  field: AskField;
  value: V | undefined;
  change(value: V | undefined): void;
  /** The id of the control a label points at. */
  id: string;
  /** The ids of the help or error line under it. */
  describedBy?: string;
  invalid?: boolean;
}
