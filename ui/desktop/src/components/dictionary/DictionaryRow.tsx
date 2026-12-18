import { memo, useId } from 'react';
import type { DictionaryEntryView } from '../../api';
import { Dictionary, Pencil, withPrivateBadge } from '../icons/app-icons';
import { Button } from '../ui/button';
import { IconAction, RowActions, RowContextMenu, type RowActionItem } from '../ui/row-actions';
import { DICTIONARY_LABELS } from './copy';
import { groupOf, lineTwo, usesMeta, type SettledKind } from './rows';

/** The dictionary glyph with the lock badge: private is a shape, not a tint. */
const PrivateTerm = withPrivateBadge(Dictionary, 'PrivateDictionaryTerm');

export interface DictionaryRowActions {
  onEdit: (entry: DictionaryEntryView) => void;
  onCopy: (entry: DictionaryEntryView) => void;
  /** Present when the row names the chat it came from (`suggested_in`). */
  onOpenChat?: (entry: DictionaryEntryView) => void;
  onMakePublic: (entry: DictionaryEntryView) => void;
  onMakePrivate: (entry: DictionaryEntryView) => void;
  onDelete: (entry: DictionaryEntryView) => void;
  onAccept: (entry: DictionaryEntryView) => void;
  onDismiss: (entry: DictionaryEntryView) => void;
  onKeep: (entry: DictionaryEntryView) => void;
  onRemove: (entry: DictionaryEntryView) => void;
}

export interface DictionaryRowProps extends DictionaryRowActions {
  entry: DictionaryEntryView;
  /** The person acted on this row while the pointer held the list: it says so, in place. */
  settled?: SettledKind;
  /** Writes are refused here (managed policy, or a backend from before the dictionary). */
  readOnly?: boolean;
  deleteAllowed?: boolean;
  /** Whether a tier change is admitted (`authority.tier_change.allowed`). */
  tierChangeAllowed: boolean;
  tierChangeReason?: string | null;
}

/**
 * One term ("Rows" in `docs/dictation/dictionary.md`): the written form in
 * `text-label` with the lock badge when private, one muted second line, then
 * the meta ("12 uses") at rest, which gives way to one primary `IconAction` and
 * the `⋯` menu on hover or focus. The same menu opens on right click,
 * Shift+F10 and the ContextMenu key.
 *
 * A row that waits for the person (a suggestion, or the agent's row not yet
 * kept) shows its two answers as small text buttons that are always visible,
 * so every pending row reads the same way and nothing hides behind a hover:
 *
 * | Row | Always visible | Primary on hover | Menu |
 * |---|---|---|---|
 * | Active | | Edit | Edit…, Copy term, Open the chat it came from, Make public… or Make private…, Delete… |
 * | Suggested | Keep, Dismiss | | Edit…, Copy term, Open the chat it came from |
 * | Added by the agent, unreviewed | Keep, Remove | | Edit…, Copy term, Open the chat it came from |
 *
 * The buttons are 28px, inside the row's two text lines, so a pending row keeps
 * the pitch every other row has (`rowWindow.ts` measures one pitch for all).
 *
 * Memoized: the page passes callbacks that keep their identity, so a drawn row
 * renders again only when its entry or its state changes.
 */
export default memo(DictionaryRow);

function DictionaryRow({
  entry,
  settled,
  readOnly = false,
  deleteAllowed = true,
  tierChangeAllowed,
  tierChangeReason,
  ...actions
}: DictionaryRowProps) {
  const titleId = useId();
  const kind = groupOf(entry);
  const term = entry.written;
  const name = (action: string) => DICTIONARY_LABELS.rowAction(action, term);

  const common: RowActionItem[] = [
    ...(readOnly
      ? []
      : [
          {
            label: DICTIONARY_LABELS.editMenu,
            action: 'edit' as const,
            onSelect: () => actions.onEdit(entry),
          },
        ]),
    { label: DICTIONARY_LABELS.copyTerm, action: 'copy', onSelect: () => actions.onCopy(entry) },
    ...(entry.suggested_in && actions.onOpenChat
      ? [
          {
            label: DICTIONARY_LABELS.openChat,
            action: 'open' as const,
            onSelect: () => actions.onOpenChat!(entry),
          },
        ]
      : []),
  ];

  let primary: React.ReactNode = null;
  let answers: React.ReactNode = null;
  let menu: RowActionItem[];
  if (kind === 'suggested' || kind === 'agent') {
    const suggestion = kind === 'suggested';
    // Keep is a write; Dismiss and Remove answer as a delete does (managed policy may refuse
    // writes and still allow both), so each follows its own authority.
    answers = (
      <div className="flex shrink-0 items-center gap-1" data-dictionary-answers="">
        {readOnly ? null : (
          <Button
            type="button"
            size="sm"
            variant="secondary"
            aria-label={name(DICTIONARY_LABELS.keep)}
            onClick={() => (suggestion ? actions.onAccept(entry) : actions.onKeep(entry))}
            data-testid={suggestion ? 'dictionary-row-accept' : 'dictionary-row-keep'}
          >
            {DICTIONARY_LABELS.keep}
          </Button>
        )}
        <Button
          type="button"
          size="sm"
          variant="ghost"
          aria-label={name(suggestion ? DICTIONARY_LABELS.dismiss : DICTIONARY_LABELS.remove)}
          disabled={!deleteAllowed}
          onClick={() => (suggestion ? actions.onDismiss(entry) : actions.onRemove(entry))}
          data-testid={suggestion ? 'dictionary-row-dismiss' : 'dictionary-row-remove'}
        >
          {suggestion ? DICTIONARY_LABELS.dismiss : DICTIONARY_LABELS.remove}
        </Button>
      </div>
    );
    menu = common;
  } else {
    primary = readOnly ? null : (
      <IconAction
        icon={Pencil}
        label={name(DICTIONARY_LABELS.edit)}
        tooltip={DICTIONARY_LABELS.edit}
        onSelect={() => actions.onEdit(entry)}
        testId="dictionary-row-edit"
      />
    );
    const tierItem: RowActionItem =
      entry.tier === 'private'
        ? {
            label: DICTIONARY_LABELS.makePublic,
            action: 'publicity',
            onSelect: () => actions.onMakePublic(entry),
            disabled: !tierChangeAllowed,
            testId: 'dictionary-make-public',
          }
        : {
            label: DICTIONARY_LABELS.makePrivate,
            action: 'publicity',
            onSelect: () => actions.onMakePrivate(entry),
            disabled: !tierChangeAllowed,
            testId: 'dictionary-make-private',
          };
    menu = [
      ...common,
      { kind: 'separator' },
      ...(readOnly
        ? []
        : [
            tierItem,
            ...(!tierChangeAllowed && tierChangeReason
              ? [{ kind: 'label' as const, label: tierChangeReason }]
              : []),
          ]),
      {
        label: DICTIONARY_LABELS.delete,
        action: 'delete',
        onSelect: () => actions.onDelete(entry),
        disabled: !deleteAllowed,
        destructive: true,
        testId: 'dictionary-row-delete',
      },
    ];
  }

  const meta = settled ? DICTIONARY_LABELS.settled[settled] : usesMeta(entry);

  return (
    <RowContextMenu items={menu} disabled={!!settled}>
      <div
        className="biorouter-list-row br-dictionary-row flex items-center gap-3 px-3 py-2.5"
        data-dictionary-row={entry.id}
        data-dictionary-group={kind}
        data-settled={settled}
        aria-busy={settled ? true : undefined}
      >
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-1.5">
            <p id={titleId} className="min-w-0 truncate text-label text-text-default">
              {term}
            </p>
            {entry.tier === 'private' ? (
              <PrivateTerm
                className="br-dictionary-private-glyph"
                role="img"
                aria-label={DICTIONARY_LABELS.privateTerm}
                data-testid="dictionary-row-private"
              />
            ) : null}
          </div>
          <p
            className="truncate text-supporting text-text-muted"
            data-testid="dictionary-row-line-two"
          >
            {lineTwo(entry)}
          </p>
        </div>
        {settled ? (
          <span className="shrink-0 text-supporting text-text-muted" role="status">
            {meta}
          </span>
        ) : (
          <>
            {answers}
            <RowActions
              primary={primary}
              menu={menu}
              meta={meta ?? undefined}
              menuLabel={DICTIONARY_LABELS.moreActions(term)}
            />
          </>
        )}
      </div>
    </RowContextMenu>
  );
}
