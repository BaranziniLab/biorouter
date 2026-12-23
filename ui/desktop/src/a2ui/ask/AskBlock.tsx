import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import { Button } from '../../components/ui/button';
import { ChevronDown } from '../../components/icons/app-icons';
import { InfoTip } from '../../components/ui/info-tip';
import { apiKeyShapeIn, KEY_PASTE_COPY } from '../../utils/apiKeyShape';
import { record } from '../data';
import { answerWords, fieldWords } from './answerWords';
import { AnswerChips } from './AnswerChips';
import { choicesOf, isChips, shownFields, startAnswer, startValue, tableOf } from './ask';
import type { AskHost } from './askHost';
import { isPastRange, problems, tooLong } from './check';
import { FileField } from './FileField';
import { hasTrack, NumberField } from './NumberField';
import { BooleanField, ChoiceField } from './Options';
import { TableField } from './TableField';
import { DateField, TextField } from './TextBox';
import type { Answer, Ask, AskField, AskState } from './types';
import './ask.css';

const COPY = {
  send: 'Send',
  edit: 'Edit in the composer',
  skip: 'Skip',
  skipped: 'Skipped',
  soon: 'Ready when the reply ends',
  more: 'More options',
  askedBy: (server: string) => `Asked by the ${server} extension`,
} as const;

export interface AskBlockProps {
  ask: Ask;
  state: AskState;
  host?: AskHost;
  /** Sends the words. `false` means they were not sent, and the block can send again. */
  send(text: string, answer: Answer): boolean | Promise<boolean>;
  /** Puts the words in the composer instead. */
  draft?(text: string): void;
  /** Release a waiting request without an answer. */
  skip?(): Promise<void>;
  /** A closed ask that was passed over (`wasSkipped`). */
  skipped?: boolean;
  confirmSuggestions?: boolean;
  /** Hears of each edit first. `false` refuses it, and the field keeps the value it had. */
  changed?(name: string, value: unknown): boolean;
}

/** One block that asks: a question, up to three, or a form. One Send, whatever is in it. */
export function AskBlock(props: AskBlockProps) {
  // Another ask is another answer: nothing filled in may carry over.
  return <DismissibleAsk key={props.ask.key} {...props} />;
}

function DismissibleAsk(props: AskBlockProps) {
  const [dismissed, setDismissed] = useState(false);
  if (props.state === 'closed' || dismissed)
    return <ClosedAsk ask={props.ask} skipped={props.skipped} />;
  return (
    <OpenBlock
      {...props}
      skip={props.state === 'open' ? async () => setDismissed(true) : props.skip}
    />
  );
}

const askedWords = (ask: Ask) => ask.title ?? ask.fields[0]?.label ?? '';

/** The width a block takes: a table the whole column, words no more than they need to be read. */
const isWide = (ask: Ask) => ask.fields.some(({ type }) => type === 'table');

function Head({ ask, title, id }: { ask: Ask; title?: string; id?: string }) {
  const [field] = ask.fields;
  const own = ask.kind === 'question' && ask.fields.length === 1 ? field.help : ask.note;
  const notes = [ask.server && COPY.askedBy(ask.server), own].filter(
    (note) => typeof note === 'string' && note !== ''
  ) as string[];
  if (!title && !notes.length) return null;
  return (
    <div className="br-ask-head">
      {title && (
        <p className="br-ask-title" id={id}>
          {title}
        </p>
      )}
      {notes.map((note) => (
        <p key={note} className="br-ask-note">
          {note}
        </p>
      ))}
    </div>
  );
}

/** What an ask says without its controls: each title, and what there was to choose or fill in. */
function wordsOf(ask: Ask) {
  const line = (field: AskField) =>
    field.type === 'choice'
      ? choicesOf(field)
          .map(({ label }) => label)
          .join(', ')
      : '';
  const questions = ask.kind === 'question' || (!ask.title && ask.fields.length === 1);
  return questions
    ? ask.fields.map((field) => ({ title: field.label, rest: line(field) }))
    : [
        {
          title: ask.title,
          // What **More options** held was not on the screen, so it is not named here.
          rest: ask.fields.flatMap(({ label, more }) => (more ? [] : [label])).join(', '),
        },
      ];
}

/** The same as lines of text: what copying a message takes of a question that is still open. */
const copyOf = (ask: Ask) =>
  wordsOf(ask)
    .flatMap(({ title, rest }) => [title, rest])
    .filter(Boolean)
    .join('\n');

/**
 * A transcript card keeps the question and its original options. The transcript may have moved on
 * for several reasons, so only a recorded skip is labeled.
 */
function ClosedAsk({ ask, skipped }: { ask: Ask; skipped?: boolean }) {
  return (
    <div className="br-ask" data-kind={ask.kind} data-state="closed">
      {wordsOf(ask).map(({ title, rest }, at) => (
        <div key={at} className="br-ask-head">
          {title && <p className="br-ask-title">{title}</p>}
          {(skipped || rest) && <p className="br-ask-note">{skipped ? COPY.skipped : rest}</p>}
        </div>
      ))}
    </div>
  );
}

const NUMBERS = ['No', 'One', 'Two', 'Three', 'Four', 'Five'];

/** What a screen reader hears when a question becomes answerable while the person is there. */
function announcement(ask: Ask, above: boolean): string {
  const words = askedWords(ask);
  const line = `${ask.kind === 'question' ? 'Question' : 'Form'}: ${words}`;
  if (!isChips(ask)) return line;
  const count = choicesOf(ask.fields[0]).length;
  return `${line} ${NUMBERS[count]} answers ${above ? 'above the message field' : 'below it'}.`;
}

const noHost = { subscribe: () => () => {}, place: () => 'transcript' as const };

/** Everything in a field a person can type in or choose with, in the order it is drawn. */
const CONTROLS =
  'input:not([disabled]), textarea:not([disabled]), button:not([disabled]), [role="slider"][tabindex="0"]';

/** The control focus belongs on: of a group of radios, the chosen one. */
function firstControl(field: Element | undefined): HTMLElement | undefined {
  if (!field) return undefined;
  return (
    field.querySelector<HTMLElement>(
      'input[type="radio"]:checked, [role="radio"][aria-checked="true"]'
    ) ??
    field.querySelector<HTMLElement>(CONTROLS) ??
    undefined
  );
}

function OpenBlock({
  ask,
  state,
  host,
  send,
  draft,
  skip,
  changed,
  confirmSuggestions,
}: AskBlockProps) {
  const base = useId();
  const root = useRef<HTMLDivElement>(null);
  const [confirmed, setConfirmed] = useState<ReadonlySet<string>>(new Set());
  const [answer, setAnswer] = useState<Answer>(() => startAnswer(ask));
  // A problem is said once the person left the field or tried to send, not while they type. One that
  // more typing or picking cannot mend is said at once.
  const [left, setLeft] = useState<ReadonlySet<string>>(new Set());
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [keyFrom, setKeyFrom] = useState<string | null>(null);

  const words = useMemo(() => answerWords(ask, answer), [ask, answer]);
  const wrong = useMemo(() => problems(ask, answer), [ask, answer]);
  const long = useMemo(() => tooLong(ask, answer), [ask, answer]);
  const fields = shownFields(ask, answer);
  const pending = confirmSuggestions
    ? fields.filter(
        (field) =>
          !confirmed.has(field.name) &&
          fieldWords(field, startValue(field)) &&
          fieldWords(field, answer.values[field.name])
      )
    : [];
  const needsConfirmation = pending.length > 0;
  const ready = Object.keys(wrong).length === 0 && !needsConfirmation;
  const skipOnly = ask.skipOnly === true;
  const canSend = state === 'open' || state === 'waiting';
  const waiting = state === 'waiting';
  const chips = useMemo(() => isChips(ask), [ask]);

  // Set at once, so a second press in the same moment finds it. A render would be too late.
  const sent = useRef(false);
  const deliver = useCallback(async (run: () => boolean | Promise<boolean>) => {
    if (sent.current) return;
    sent.current = true;
    setBusy(true);
    let taken = false;
    try {
      taken = await run();
    } catch {
      // Not taken: the words are still here, and Send can be pressed again.
    } finally {
      if (!taken) {
        sent.current = false;
        setBusy(false);
      }
    }
  }, []);

  const submit = (anyway = false) => {
    if (!canSend || needsConfirmation || skipOnly) return;
    if (!ready) {
      setTried(true);
      const first = fields.find(({ name }) => wrong[name]);
      const node = [...(root.current?.querySelectorAll('[data-field]') ?? [])].find(
        (item) => item.getAttribute('data-field') === first?.name
      );
      firstControl(node)?.focus();
      return;
    }
    // A waiting answer does not pass the composer, which asks this about every message.
    const shape = waiting && !anyway ? apiKeyShapeIn(words) : null;
    setKeyFrom(shape);
    if (shape) return;
    void deliver(() => send(words, answer));
  };

  // The latest press, for buttons that live in the composer and must not be registered anew.
  const latest = useRef({ choose: (_label: string) => {}, skip: () => {} });
  useEffect(() => {
    latest.current = {
      choose: (label) => {
        const chosen = { ...answer, values: { [ask.fields[0].name]: label } };
        void deliver(() => send(answerWords(ask, chosen), chosen));
      },
      skip: () => {
        void deliver(async () => {
          await skip?.();
          return true;
        });
      },
    };
  });
  const choose = useCallback((label: string) => latest.current.choose(label), []);
  const pass = useCallback(() => latest.current.skip(), []);

  const canSkip = canSend && !!skip;
  const asks = canSend && (chips || waiting);
  // The host decides where the answers go just after this commit, and they are drawn once it has.
  const [placed, setPlaced] = useState(!host);
  useEffect(() => {
    if (!host || !asks) return;
    const close = host.open({
      key: ask.key,
      title: askedWords(ask),
      options: chips ? choicesOf(ask.fields[0]).map(({ label }) => label) : [],
      waiting,
      choose,
      skip: canSkip ? pass : undefined,
    });
    queueMicrotask(() => setPlaced(true));
    return close;
  }, [host, asks, ask, chips, waiting, canSkip, choose, pass]);
  const { subscribe } = host ?? noHost;
  const place = useSyncExternalStore(subscribe, () => (host ?? noHost).place(ask.key));
  const above = place === 'composer';

  // Said only when the block became answerable in front of the person, never for a chat just opened.
  const [announced, setAnnounced] = useState(false);
  const before = useRef<AskState | null>(waiting ? 'soon' : null);
  useEffect(() => {
    const was = before.current;
    before.current = state;
    if (was === 'soon' && canSend) setAnnounced(true);
  }, [state, canSend]);
  const status = (
    <span className="sr-only" role="status">
      {announced && (placed || !chips) && announcement(ask, above)}
    </span>
  );

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.altKey) return;
    const target = event.target as HTMLElement;
    if (event.metaKey || event.ctrlKey) {
      event.preventDefault();
      submit();
      return;
    }
    const oneLine =
      (target instanceof HTMLTextAreaElement && target.dataset.long === undefined) ||
      (target instanceof HTMLInputElement &&
        !['radio', 'checkbox'].includes(target.type) &&
        target.getAttribute('role') !== 'combobox');
    if (!oneLine || event.shiftKey) return;
    event.preventDefault();
    const own = target.closest('[data-field]');
    const boxes = [
      ...(own?.querySelectorAll<HTMLElement>('input[type="text"], input:not([type]), textarea') ??
        []),
    ];
    const next = target.matches('[type="search"]') ? undefined : boxes[boxes.indexOf(target) + 1];
    if (next) next.focus();
    else if (ask.fields.length === 1) submit();
    else {
      const all = [...(root.current?.querySelectorAll('[data-field]') ?? [])];
      const after = all.slice(own ? all.indexOf(own) + 1 : 0).map(firstControl);
      (after.find(Boolean) ?? root.current?.querySelector<HTMLElement>('[data-send]'))?.focus();
    }
  };

  const openMore = () => {
    const first = ask.fields.find(({ more }) => more === true)?.name;
    setAnswer((was) => ({ ...was, moreOpened: true }));
    // The button that had focus is gone with the next paint.
    requestAnimationFrame(() => {
      const node = [...(root.current?.querySelectorAll('[data-field]') ?? [])].find(
        (item) => item.getAttribute('data-field') === first
      );
      firstControl(node)?.focus();
    });
  };

  const question = ask.kind === 'question';
  const single = ask.fields.length === 1;
  const title = ask.title ?? (single ? ask.fields[0].label : undefined);
  // Words are drawn once: a lone field's label may be the title, a title may be the question that the
  // one field answers, and a table's columns name themselves.
  const type = ask.fields[0]?.type;
  const asked = type !== 'boolean' && /\?\s*$/.test(ask.title ?? '');
  const titled = single && (!ask.title || asked || type === 'table');
  const titleId = `${base}title`;
  const tables = fields.filter((field) => field.type === 'table' && !tableOf(field).edit.length);
  const picked = tables.length === 1 ? answer.values[tables[0].name] : undefined;
  const rows = Array.isArray(picked) ? picked.length : 0;

  if (chips) {
    const { label } = ask.fields[0];
    return (
      <div
        className="br-ask"
        data-kind="question"
        data-state={state}
        data-copy={copyOf(ask)}
        role="group"
        aria-label={label}
      >
        <Head ask={ask} title={label} />
        {asks && placed && !above && (
          <AnswerChips
            label={label}
            options={choicesOf(ask.fields[0]).map((choice) => choice.label)}
            choose={choose}
            skip={canSkip ? pass : undefined}
          />
        )}
        {status}
      </div>
    );
  }

  return (
    <div
      ref={root}
      className="br-ask"
      data-kind={ask.kind}
      data-state={state}
      data-copy={copyOf(ask)}
      data-wide={isWide(ask) ? '' : undefined}
      role="group"
      aria-labelledby={title ? titleId : undefined}
      onKeyDown={onKeyDown}
    >
      <Head ask={ask} title={title} id={titleId} />
      {fields.map((field, at) => {
        const problem = wrong[field.name] ?? long[field.name];
        const show =
          problem &&
          (tried ||
            field.name in long ||
            (left.has(field.name) && !isEmpty(answer.values[field.name])) ||
            isPastRange(field, answer.values[field.name]));
        return (
          <Field
            key={field.name}
            field={field}
            id={`${base}field-${at}`}
            labelHidden={titled}
            alone={single && !ask.title}
            helpFirst={question}
            labelledBy={titled ? titleId : undefined}
            compact={!question}
            keepGenericChoices={ask.fields.some(
              ({ when }) => record(when) && when.name === field.name
            )}
            problem={show ? problem : undefined}
            value={answer.values[field.name]}
            change={(value) => {
              if (changed?.(field.name, value) === false) return;
              setKeyFrom(null);
              // Editing one part of a collection can leave other suggested parts in the answer.
              if (!Array.isArray(startValue(field)))
                setConfirmed((was) => new Set([...was, field.name]));
              setAnswer((was) => {
                const values = { ...was.values };
                if (value === undefined) delete values[field.name];
                else values[field.name] = value;
                return { ...was, values };
              });
            }}
            leave={() => {
              if (!left.has(field.name)) setLeft(new Set([...left, field.name]));
            }}
          />
        );
      })}
      {!answer.moreOpened && ask.fields.some(({ more }) => more === true) && (
        <button type="button" className="br-ask-more" aria-expanded="false" onClick={openMore}>
          {COPY.more}
          <ChevronDown aria-hidden />
        </button>
      )}
      {keyFrom && (
        <div className="br-ask-error" role="alert">
          {KEY_PASTE_COPY.warning(keyFrom)}{' '}
          <InfoTip label={KEY_PASTE_COPY.helpName} help={KEY_PASTE_COPY.help} />
        </div>
      )}
      <div className="br-ask-actions">
        {!skipOnly && (
          <Button
            type="button"
            data-send=""
            disabled={!canSend || !ready || busy}
            onClick={() => submit(!!keyFrom)}
          >
            {keyFrom
              ? KEY_PASTE_COPY.sendAnyway
              : rows
                ? `${COPY.send} ${rows} ${rows === 1 ? 'row' : 'rows'}`
                : COPY.send}
          </Button>
        )}
        {canSend && needsConfirmation && (
          <Button
            type="button"
            variant="secondary"
            disabled={busy}
            onClick={() =>
              setConfirmed((was) => new Set([...was, ...pending.map(({ name }) => name)]))
            }
          >
            Confirm suggested values
          </Button>
        )}
        {state === 'soon' && <p className="br-ask-note">{COPY.soon}</p>}
        {canSkip && (
          <Button
            type="button"
            variant="ghost"
            className="br-ask-quiet"
            disabled={busy}
            onClick={pass}
          >
            {COPY.skip}
          </Button>
        )}
        {canSend && !waiting && draft && (
          <Button
            type="button"
            variant="ghost"
            className="br-ask-quiet"
            disabled={!words || needsConfirmation || busy}
            onClick={() => draft(words)}
          >
            {COPY.edit}
          </Button>
        )}
      </div>
      {status}
    </div>
  );
}

const isEmpty = (value: unknown) =>
  value === undefined || value === '' || (Array.isArray(value) && !value.length);

/** One field: its label, its control, and one line under it that is its help or what is wrong. */
function Field({
  field,
  value,
  change,
  leave,
  id,
  problem,
  labelHidden,
  alone,
  helpFirst,
  labelledBy,
  compact,
  keepGenericChoices,
}: {
  field: AskField;
  value: unknown;
  change(value: unknown): void;
  leave(): void;
  id: string;
  problem?: string;
  /** The title of the block says it already. */
  labelHidden: boolean;
  /** The block is this field and has its name: a second group by that name would be said twice. */
  alone: boolean;
  /** A question's note belongs to its words; a field's help to its control. */
  helpFirst: boolean;
  labelledBy?: string;
  compact: boolean;
  keepGenericChoices: boolean;
}) {
  const help = typeof field.help === 'string' ? field.help : undefined;
  const line = problem ?? (helpFirst ? undefined : help);
  const lineId = `${id}-line`;
  const labelId = `${id}-label`;
  const common = {
    field,
    change,
    id,
    describedBy: line ? lineId : undefined,
    invalid: !!problem,
  };
  const name = labelledBy ?? labelId;
  let control: ReactNode;
  // A group of controls is named by its legend, one control by its label.
  let group = false;
  let ownLabel = false;
  switch (field.type) {
    case 'choice':
      group = true;
      control = (
        <ChoiceField
          {...common}
          value={value as string}
          compact={compact}
          labelledBy={name}
          keepGenericChoices={keepGenericChoices}
        />
      );
      break;
    case 'number':
      ownLabel = hasTrack(field);
      control = (
        <NumberField {...common} value={value as number} labelHidden={ownLabel && labelHidden} />
      );
      break;
    case 'date':
      control = <DateField {...common} value={value as string} />;
      break;
    case 'boolean':
      ownLabel = true;
      control = <BooleanField {...common} value={value as boolean} />;
      break;
    case 'table':
      group = true;
      control = <TableField {...common} value={value as string[]} labelledBy={name} />;
      break;
    case 'file':
      group = true;
      control = <FileField {...common} value={value as string} labelledBy={name} />;
      break;
    default:
      control = <TextField {...common} value={value as string} />;
  }
  const note = line && (
    <p id={lineId} className={problem ? 'br-ask-error' : 'br-ask-note'}>
      {line}
    </p>
  );
  const hidden = labelHidden ? 'sr-only' : undefined;
  const frame = {
    'data-field': field.name,
    'data-type': field.type,
    onBlur: (event: FocusEvent<HTMLElement>) => {
      if (!event.currentTarget.contains(event.relatedTarget)) leave();
    },
  };
  if (group && alone)
    return (
      <div {...frame} className="br-ask-field">
        {control}
        {note}
      </div>
    );
  if (group)
    return (
      <fieldset {...frame} className="br-ask-field">
        <legend id={labelId} className={hidden}>
          {field.label}
        </legend>
        {helpFirst && !labelHidden && help && <p className="br-ask-note">{help}</p>}
        {control}
        {note}
      </fieldset>
    );
  return (
    <div {...frame} className="br-ask-field">
      {!ownLabel && (
        <label id={labelId} htmlFor={id} className={hidden}>
          {field.label}
        </label>
      )}
      {control}
      {note}
    </div>
  );
}
